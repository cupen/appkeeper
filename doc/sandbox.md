# 进程沙箱

## 用法

`[program.<名>]` 可声明 `sandbox` 表限制该程序及其派生进程；`cpu`、`mem`、
`file` 三个字段彼此独立，省略即不限制（`sandbox = {}` 与不声明一致）：

```toml
[program.api]
command = "/opt/app/api-server"
sandbox = {
  cpu = 1.5,                 # CPU 核数（可为小数），整棵进程树合计
  mem = "512MB",             # 内存上限（KB/MB/GB，1024 进制），整棵进程树合计
  file = ["/opt/app:r", "/srv/api/data:rw"],
}
```

`file` 一旦出现即为白名单：`r` 允许读取、列目录与执行，`rw` 另允许创建、
修改、删除、改名与截断；子目录更宽权限覆盖祖先。`file = []` 拒绝全部文件
访问（不是「不限制」）。`work_dir`、`/tmp` 与动态库目录不会被隐式放行——
动态链接程序通常需显式加 `/usr:r`、`/lib:r`、`/lib64:r`，遗漏会在 exec
阶段失败。

仅支持 Linux（其他平台校验即拒绝），首期不做网络隔离；只降低**可信程序**
的意外影响面，不承诺防御主动逃逸。限制无法完整应用时程序拒绝启动并报出
原因，不以部分隔离状态运行；沙箱配置参与定义哈希，经 `ak apply` 停旧启新
生效。

## 实现原理

沙箱由两个互相独立的机制构成：文件访问白名单用 **Landlock**，CPU / 内存限额
用 **cgroup v2**。两者都在业务程序 exec 之前建立；任一已声明的限制无法完整
应用时程序拒绝启动并报出原因，不会以部分隔离或无隔离状态继续运行。

### 文件白名单（Landlock）

- 每条规则 `<绝对目录>:<权限>` 编译为 Landlock 规则集，在 exec 前对程序及其
  派生进程生效；子目录的更宽权限覆盖祖先目录，与规则书写顺序无关。
- 白名单不会放大 Unix 用户、文件权限或其他系统访问控制原本不允许的能力。
- `chmod`、`chown` 等元数据操作不在限制范围内。
- appkeeper 已建立并交给子进程的 stdout/stderr 管道保持可用，日志接管不受
  影响。
- 内核未启用 Landlock 或规则无法建立时，程序不启动，错误说明能力与原因；
  其他未请求沙箱的程序不受影响。

### CPU / 内存限额（cgroup v2）

内核不允许装着进程的 cgroup 再向下分发控制器（no-internal-process 约束），
daemon 自身所在的 cgroup 拿不到 `cpu.max` / `memory.max`。因此 appkeeper 不把
叶子组挂在 daemon 自身 cgroup 下，而是从 daemon cgroup 的父级起逐级向上，选
第一个同时满足三条的祖先：

1. `cgroup.procs` 为空（没有成员进程）；
2. `cgroup.subtree_control` 已启用 `cpu` 与 `memory`；
3. 允许 appkeeper 在其下创建子组。

在该祖先下创建或复用名为 `ak-sandbox` 的分支，在分支的 `subtree_control` 中
幂等启用 `+cpu +memory`，每次运行的叶子组挂在分支下。appkeeper 只写这个自建
分支与叶子组；任何祖先的 `subtree_control` 与 `procs` 都只读——不会自动
sudo、不改 systemd 配置、不移动 daemon。声明了沙箱的程序都没有 `cpu`/`mem`
时，不创建分支、不写任何控制器文件。

常见落点：系统服务 daemon 为 `system.slice/ak-sandbox`；用户级 daemon 为
`user@<uid>.service/ak-sandbox`（logind 为用户 service 委派
`cpu memory pids`）。`app.slice` 等 systemd 自建 slice 对 `cpu` 按需启用，
规则会自然跳过它们。

### 失败诊断

找不到合格祖先时，错误从近到远逐级给出被否决的 cgroup 路径与原因（有成员
进程 / 缺 `+cpu +memory` 并列出现有控制器 / 不可写）。可行性判断依据实际的
内核接口、当前 cgroup 层级与控制器状态，与进程是 root 还是普通用户无关。

### 生命周期

- 声明了 `cpu`/`mem` 的程序退出或被停止后，其叶子 cgroup 在本次进程树完全
  退出时清理，不影响其他程序。
- daemon 退出时，`ak-sandbox` 分支已空则一并删除；仍有其他叶子则保留。
- 沙箱配置参与程序定义哈希，配置变更经既有 reload / apply 流程生效，重启后
  使用新限制。
