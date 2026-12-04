# `ak compose up` 规则

基础用法见 README「`ak compose up`：声明式一条命令」。本文是完整规则。

## 发现与命名

- 只在 `dir`（缺省 `.`）下找 `appkeeper.toml`，**不向上递归**；找不到即报错
  并列出查找路径。`-f/--file <路径>` 显式指定声明文件（文件名不受限）。
- app 名即注册记录的文件名，缺省取声明文件所在目录名，`--name` 覆盖；声明里
  写 `[app] name` 时必须与最终记录名一致，否则以用法错误拒绝；保留字 `all`
  拒绝。描述 `[app] desc` 随声明文件生效。
- 旗标仅 `-f`、`--name`、`--force`、`--json` 与可重复的 `-e NAME=VALUE`；
  内容微调旗标（`--restart`、`--priority` 等）以用法错误拒绝——声明文件是
  唯一内容事实源。

## 占位符

声明里可写 `${NAME}` 引用本次调用的变量，用 `-e NAME=VALUE` 传值（可重复）：

```toml
[program.web]
command = "python -m http.server ${PORT:-8000}"
```

```bash
ak compose up -e PORT=9090      # 落盘记录里就是 9090
```

- `${NAME:-default}`：未传值时用默认值；`$$` 是字面 `$`（`$${NAME}` 原样
  留给程序）。
- **未传值且无默认值的 `${NAME}` 原样保留**，交给程序的 shell 处理——既有
  声明里的 `${HOME}`、`${program.web.pid}`（运行期动作变量）不因 `-e` 失效；
  `-e` 只替换它被显式给到的名字。
- 变量值只作用于本次调用，**不落盘**：记录里存的是替换后的快照；值变了再
  up 就是一次普通的有差异更新。

## 执行（daemon-first）

按 priority 与 depends_on 拉起全部声明的程序，逐个等启动判定通过后注册记录
才落盘 `app_dir` 顶层；任一失败则停掉本轮已拉起的程序、清理占位，零残留
非零退出。进度逐程序流式打印，`--json` 直通帧流。

## 同名撞名

提交前守护进程先做无副作用预览比对：

- 渲染结果与注册记录**逐字节一致** → 无操作（未运行的按守护启动规则补拉起）；
- 有差异，或同名记录是 `ak run` 产物（`app_dir/adhoc/`）→ TTY 交互确认后
  停旧、重写、按新配置拉起；
- 同名记录是外部部署链接 → 一律拒绝并提示先 `ak remove <名>`，`--force`
  也不放行。

非交互形态（管道 / CI）：需确认的分类默认拒绝——零副作用、非零退出、提示加
`--force`；`--force` 即交互答「是」的直通版。

## Windows 提示

`compose up` 依赖守护进程在线；后台拉起在 Windows 上建议先在另一个终端
`ak daemon start --foreground` 显式起守护，再跑 `compose up`。

## 防复活

dev 栈不希望关掉后又自己爬起来——声明里用 `restart = "unless-stopped"`
（或 `no`），收工时 `ak stop <app>/all`。用户停止记录持久化在 `state_dir`，
跨守护进程重启、重启机器都不会复活；想拉起时 `ak start <app>/all`。
