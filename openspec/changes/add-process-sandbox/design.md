## Context

`ManagedProgram` 直接拥有 `std::process::Child`，现有 Unix `pre_exec` 已负责进程组、用户/组和 umask；日志由 daemon 建立的 stdout/stderr 管道接管。目标是给这条路径增加内核级限制，不引入容器执行层。

实现受三条约束：Rust `pre_exec` 只能执行 async-signal-safe 操作；cgroup 加入进程需要在父进程侧完成；任何限制失败都不能留下短暂的无限制执行窗口。规格中的配置与行为契约见 `specs/process-sandbox/spec.md` 和 `specs/configuration/spec.md`。

## Goals / Non-Goals

**Goals:**

- 保持未声明沙箱时的启动与运行路径不变。
- 在 exec 用户命令前完成全部限制，失败可诊断且可清理。
- 将 Linux 内核 ABI、cgroup 文件系统与平台差异收进独立模块。
- 单元测试不依赖宿主机 cgroup 配置；真实能力用隔离的 e2e 环境验证。

**Non-Goals:**

- 不把 cgroup 当作文件权限机制，也不以 rlimit 替代进程树内存/CPU 限额。
- 不修改 daemon 自身 systemd unit 的 `ProtectSystem` 等沙箱指令。
- 不承诺 `file` 对符号链接后续替换、已继承文件描述符、元数据操作或网络的额外防护。

## Decisions

### D1: 独立的 Linux `sandbox` 模块，不扩展 transport 或状态投影

新增 `src/sandbox.rs` 作为 Linux 实现入口，下设 Landlock 与 cgroup 两部分；非 Linux 提供仅为配置拒绝路径服务的最小接口。`ResolvedProgram` 持有解析后的 `Option<SandboxSpec>`，参与现有 `def_hash`，无需新增控制面字段或 WS 帧。

`ProgramRaw` 用 `Option<SandboxRaw>` 区分未声明和空表；`file: Option<Vec<FileRule>>` 区分省略与显式空列表。`mem` 复用 `parse_size`，`cpu` 在解析期检查有限正数。

### D2: 父进程预建 cgroup，pre_exec 内只做固定系统调用

`PreparedSandbox::prepare` 在 fork 前完成：

- 解析并规范化目录路径，打开 `O_PATH | O_CLOEXEC` 目录描述符。
- 调用 Landlock ABI 版本查询，文件隔离要求 ABI ≥ 3（`REFER` 与 `TRUNCATE` 都要可用）：`r` 不授予 `TRUNCATE`，`rw` 授予 `TRUNCATE` 与 `REFER`；ABI 不足时拒绝启动。
- 创建本次运行的**单层**叶子 cgroup `ak-<sanitized-program>-<daemonpid>-<nanos>`（直接位于 daemon 当前 cgroup 下），读取父级 `cgroup.controllers` 判断控制器是否列出，写入 `cpu.max`/`memory.max` 后**读回校验**；叶子内控制器接口文件存在才是可用性的权威信号，不预判也不写父级 `cgroup.subtree_control`。预打开 `cgroup.procs`。

`pre_exec` 仅执行：进程组与身份设置、向预打开的 `cgroup.procs` 写入固定缓冲区中的自身 PID、调用 `prctl(PR_SET_NO_NEW_PRIVS)` 与 `landlock_restrict_self`，然后 exec。目录遍历、内存分配、日志与格式化留在父进程。cgroup 加入发生在 setuid 之前，Landlock 在之后。

ABI 常量与结构由本仓库 Linux 模块定义并做大小/布局单测；`libc` 提供 syscall、`O_PATH`、`PR_SET_NO_NEW_PRIVS` 与架构相关 syscall 号，不读取宿主机的 `/usr/include`。本实现已覆盖规范要求的 `REFER`、`TRUNCATE`，不能把 ABI 1 当作完整实现。

### D3: exec 前原子加入，避免阻塞握手死锁

仅非空沙箱启用该路径，未配置或空表沿用当前 spawn 流程。Rust `Command::spawn` 在 exec 错误通道关闭后才返回，因此不能让 `pre_exec` 阻塞等待父进程许可：

1. 父进程预建全部资源、限额与 `cgroup.procs` 描述符。
2. fork 后子进程将自身 PID 写入预打开的 `cgroup.procs`，再切换身份并应用 Landlock。
3. 任一失败经 `Command` 自带 exec 错误通道返回，父进程回收并清理资源，不执行用户命令。
4. 成功后所有限制已在 exec 前完成；没有 cgroup 加入前的业务代码执行窗口。

### D4: 只写叶子 cgroup，不接管系统资源层级

cgroup 路径从 daemon 自身 `/proc/self/cgroup` 的 v2 unified 记录推导，在其当前 cgroup 下直接创建单层叶子 `ak-<sanitized-program>-<daemonpid>-<nanos>`（不建 `ak/<name>/<generation>` 多级目录）。只读父级 `cgroup.controllers` 并在新叶子内写控制器接口，不把 daemon 移入子组、不向上修改 `cgroup.subtree_control`、不自动启用 systemd 单元或创建全局配置。

CPU 用 `cpu.max`：`cpu = N` 写成 `N * 100000 100000`，检查有限、正数与整数转换边界。内存用 `memory.max` 的绝对字节值。子进程自动继承父进程 cgroup，因此同一进程树共享上限。

如果 daemon 所在层级没有向子组开放所需控制器，即返回明确错误；不会通过把 daemon 移入新组来绕过 no-internal-process 约束。需要系统委派时，错误给出当前 cgroup 路径与缺失控制器，由部署者修复。

### D5: 生命周期与退出清理

`ManagedProgram` 以 `Option<Arc<PreparedSandbox>>` 持有本次运行的句柄（`pre_exec` 闭包借用同一个 `Arc`，直到 `Command` 释放），在自然退出、`stop`、启动失败与 apply 替换时置空，实际清理由 `PreparedSandbox::Drop` 执行一次（幂等，无双重清理）。释放是非阻塞的：叶子 `cgroup.procs` 为空时立即删除；仍有成员时把路径转入进程级、有上限的退休列表（`MAX_RETIRED`），由 supervisor 常规巡检每轮调用 `reap_retired`，仅当 `cgroup.procs` 为空时删除目录。巡检不发送信号、不等待进程、不修改全局 cgroup/systemd，因此派生进程树（包括退出后仍残留的进程组）全部退出后，本次运行的 cgroup 会被清理；该列表独立于 `ManagedProgram` 实例，程序被 remove/替换后仍会继续巡检。列表满时告警并保留目录，内存有界。`apply --restart` 对未变更程序先 `stop()` 再 `spawn()`，避免旧进程被孤立或旧句柄提前释放。

清理失败记录警告，但不将已成功 stop 的程序重新标记为 running，也不影响其他程序。空沙箱不创建 cgroup，也不增加启动握手；不把 cgroup 的存在当作进程存活检测。

### D6: 验证分层，不以宿主权限缺陷伪造通过

- 配置单测覆盖三态字段、内联/section 等价、大小与 CPU 边界、路径校验、哈希与非 Linux 拒绝。
- 纯逻辑单测覆盖 CPU 配额格式、cgroup 路径推导、规则合并、错误映射。
- Linux 内核测试在可创建临时目录且有 Landlock 的环境验证 `r`/`rw`、嵌套覆盖、拒绝白名单外路径、子进程继承与 stdout/stderr。
- cgroup e2e 在临时隔离、具备所需委派的 Linux 环境运行；读取 `/proc/<pid>/cgroup` 与叶子 `cpu.max`/`memory.max`，验证派生进程同组、限额读回与 stop 清理（超限 OOM 行为需专门负载，见“验证限制”）。宿主不满足能力时该组显式标记未执行，不以跳过冒充通过。
- 做 Linux/Windows 构建与配置拒绝路径检查；不修改 macOS 等未承诺平台的实现。

## Risks / Trade-offs

- [rootless 环境常见控制器未向当前 scope 委派] → 保持只读系统层级、明确失败；文档给出 systemd 用户/系统服务委派示例，e2e 环境显式配置权限。
- [`pre_exec` 错误难以诊断] → 预建资源、`pre_exec` 只做固定栈写入与固定 ABI 调用（向预打开 `cgroup.procs` 写 PID、`no_new_privs`、`restrict_self`），不设阻塞父握手、不存在握手超时；失败经 exec 错误通道返回并在父进程补上下文，测试覆盖每一步失败。
- [白名单遗漏动态加载器导致程序 exec 失败] → 不隐式放行系统目录，文档提供动态链接程序所需路径示例；启动失败仍走现有退避，不误报为已隔离成功。
- [Landlock ABI 随内核演进，较老内核缺少新权限位] → 首期要求 ABI ≥ 3（`REFER` + `TRUNCATE`），运行时查询 ABI，不足即拒绝启动；未来权限逐项做能力判断。
- [cgroup 内存 OOM 退出码不确定] → 不将 137 硬编码为 OOM；沿用既有退出码/重启策略，后续如需展示 OOM 原因再读 `memory.events` 并定义投影。
- [自然退出后派生进程残留在其他进程组] → 直接子进程回收后，把仍有成员的叶子交给 supervisor 的非阻塞巡检，待 `cgroup.procs` 为空再删除；程序被移除后仍持续巡检。退休列表达到容量上限时告警并保留目录，不无限占用内存。
- [文件白名单不是完整隐私或恶意代码边界] → 文档明确元数据、继承 fd、网络与其他系统接口的边界，不使用“安全容器”宣传。

## 验证限制（本轮）

- 3.3 未执行：本机 daemon 所在 scope 的 `cgroup.controllers` 只有 `memory pids`，缺 `cpu`，且没有可写的委派子树；未使用 sudo，未修改宿主 `cgroup.subtree_control` 或 systemd。`cpu.max`/`memory.max`、进程树继承与内存超限退出的真实运行仍未在委派环境验证。
- 4.3 已执行最终门禁。`cargo test --workspace --locked` 通过：主 crate 623、xtask 64、bench 2、doc tests 3 通过，39 个真实环境测试 ignored；`cargo build --release --locked` 通过；完整 `cargo run -p xtask -- e2e --no-browser` 在 216.3 秒内通过。Windows 使用本机 Rust 源码和 `-Zbuild-std` 检查 `x86_64-pc-windows-gnu`，仍在未由本 change 修改的 `src/service.rs:868` 因 `Endpoint::default_name()` 不存在而失败；干净 HEAD 同样失败，故任务保持未勾。
- 4.2 的 e2e 在 ABI 11 真内核上跑了文件白名单矩阵与 `file = []`；cgroup 生命周期在缺少委派的宿主机上显式 NOT RUN（能力缺失拒绝路径已实测）。

## Migration Plan

新增字段不影响旧配置。部署先升级单个二进制，未使用沙箱的应用不需要改动；启用沙箱前用 `ak validate` 检查配置，再在目标部署形态验证内核和 cgroup 能力。

回滚只需移除 `sandbox` 声明并按现有 apply 流程重启；若回滚到不理解该字段的旧二进制，则必须先移除声明。无需数据迁移。
