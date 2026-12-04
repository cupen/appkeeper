## Why

用户需要限制本机可信程序的意外影响面：限制 CPU、内存和文件修改范围，而不是引入一套容器运行时或镜像/网络编排体系。appkeeper 已直接持有子进程，可在现有启动路径上用 Linux 内核能力实现这一边界，无需新增外部服务。

## What Changes

- 为原生程序增加可选的 `sandbox = { cpu, mem, file }` 配置；表和三个字段均可省略，省略即不施加对应限制。
- `cpu` 与 `mem` 使用 cgroup v2 限制整个受管进程树的 CPU 核数与内存用量；`mem` 沿用现有 `MB`/`GB` 的 1024 进制解析。
- 资源限额经 appkeeper 自建的无进程分支 cgroup 施加：自动落在最近的合格祖先下（系统服务为 `system.slice/ak-sandbox`，用户级 daemon 为 `user@<uid>.service/ak-sandbox`），只写自建的 cgroup；找不到合格祖先时逐级报告原因并拒绝启动。
- `file` 使用 Landlock 实现路径白名单；配置后仅放行所列目录，`:r` 允许读取与执行，`:rw` 额外允许文件内容写入；`file = []` 拒绝所有路径访问，省略则不限制文件访问。
- 任意已声明限制无法被当前内核、权限或 cgroup 层级完整应用时，拒绝启动该程序并报告原因，不静默降级。
- 首期仅支持 Linux；非 Linux 平台显式拒绝 `sandbox` 配置。首期不支持网络隔离、路径隐藏/只读挂载、IO 限速、进程数限额或自定义 seccomp 规则。
- 保持现有直接子进程模型、日志接管、启停、重启退避、健康检查、依赖与 apply 流程不变。

## Capabilities

### New Capabilities
- `process-sandbox`: Linux 原生程序的文件访问白名单、CPU/内存资源限额及配置/启动失败语义。

### Modified Capabilities
- `configuration`: `[program.*]` 新增 `sandbox` 声明模型、校验规则和 Linux 平台约束。

## Impact

- `src/config.rs` 的配置解析、校验与定义哈希；新增 Linux 沙箱模块。
- `src/program.rs` 的 spawn/stop 清理路径；cgroup 生命周期管理；Landlock 启动前准备与 exec 前应用。
- Linux 内核 Landlock 与 cgroup v2 的运行时能力和权限边界；沿用 `libc` 依赖，不引入 Podman、Docker、containerd 或 bubblewrap。
- 配置示例、README、单元/集成/xtask e2e 测试；Windows 构建与非 Linux 拒绝路径。
