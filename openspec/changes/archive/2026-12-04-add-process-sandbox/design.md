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
- 确保分支 cgroup 就绪（规则见 D4），在其下创建本次运行的**单层**叶子 cgroup `ak-<sanitized-program>-<daemonpid>-<nanos>`；读取分支的 `cgroup.controllers` 判断控制器是否列出，写入 `cpu.max`/`memory.max` 后**读回校验**；叶子内控制器接口文件存在才是可用性的权威信号，不预判。预打开 `cgroup.procs`。

`pre_exec` 仅执行：进程组与身份设置、向预打开的 `cgroup.procs` 写入固定缓冲区中的自身 PID、调用 `prctl(PR_SET_NO_NEW_PRIVS)` 与 `landlock_restrict_self`，然后 exec。目录遍历、内存分配、日志与格式化留在父进程。cgroup 加入发生在 setuid 之前，Landlock 在之后。

ABI 常量与结构由本仓库 Linux 模块定义并做大小/布局单测；`libc` 提供 syscall、`O_PATH`、`PR_SET_NO_NEW_PRIVS` 与架构相关 syscall 号，不读取宿主机的 `/usr/include`。本实现已覆盖规范要求的 `REFER`、`TRUNCATE`，不能把 ABI 1 当作完整实现。

### D3: exec 前原子加入，避免阻塞握手死锁

仅非空沙箱启用该路径，未配置或空表沿用当前 spawn 流程。Rust `Command::spawn` 在 exec 错误通道关闭后才返回，因此不能让 `pre_exec` 阻塞等待父进程许可：

1. 父进程预建全部资源、限额与 `cgroup.procs` 描述符。
2. fork 后子进程将自身 PID 写入预打开的 `cgroup.procs`，再切换身份并应用 Landlock。
3. 任一失败经 `Command` 自带 exec 错误通道返回，父进程回收并清理资源，不执行用户命令。
4. 成功后所有限制已在 exec 前完成；没有 cgroup 加入前的业务代码执行窗口。

### D4: 分支加叶子，只写 appkeeper 自建的 cgroup

约束（2026-12-03 实测，内核 7.3 + systemd 262）：cgroup v2 的「no internal process」约束——
装着进程的 cgroup 不能再启用（向下分发）域控制器，已分发的 cgroup 也不能再迁入进程，两者
都返回 `Device or resource busy`。daemon 自己的 cgroup 必然装着 daemon，所以挂在它下面的
叶子永远拿不到 `cpu.max`/`memory.max`。`Delegate=cpu memory` 只让 unit 自身拿到控制器，
改变不了这一点；cgroup 命名空间根同样不豁免。

规则：从 daemon 自身 cgroup 的父级起逐级向上，取第一个同时满足三条的祖先：

1. `cgroup.procs` 为空；
2. `cgroup.subtree_control` 已含 `cpu` 与 `memory`；
3. 允许 appkeeper 在其下创建子组。

在该祖先下创建或复用名为 `ak-sandbox` 的分支，在分支的 `cgroup.subtree_control` 里启用
`cpu` 与 `memory`（幂等），叶子挂在分支下。每次创建叶子前都重新确保分支就绪：分支可能
已被退出的另一个 daemon 删除。只有声明了 `cpu` 或 `mem` 的程序才会触发这条路径。

appkeeper 只写两类东西：分支目录及其 `cgroup.subtree_control`，叶子目录及其限额文件。
任何祖先的文件都只读；不 sudo、不改 systemd 配置、不移动 daemon。

没有祖先合格时拒绝启动，错误从近到远逐级给出路径与被否决的原因（有成员进程 / 缺
`+cpu +memory` 并列出实际已有 / 不可写）。

落点：系统服务 → `system.slice/ak-sandbox`；用户级 daemon → `user@<uid>.service/ak-sandbox`
（logind 稳定委派 `cpu memory pids`）。`app.slice` 与 systemd 自建的 slice 对 `cpu` 是按需
启用的（同一天内观察到两种取值），规则会自然跳过它们。

CPU 用 `cpu.max`：`cpu = N` 写成 `N * 100000 100000`，检查有限、正数与整数转换边界。内存
用 `memory.max` 的绝对字节值。进程树自动继承叶子 cgroup，因此同一进程树共享上限。

备选被否决：

- 叶子直接挂在 daemon 当前 cgroup 下（原方案）：受上述约束，任何部署都拿不到限额。
- 在 daemon cgroup 下自建中间组并在其中启用控制器：中间组可用的控制器来自 daemon
  cgroup 的 `subtree_control`，而它必然为空（装着进程），同样不可行。
- 新增 `[daemon]` 配置键显式指定分支父级：行为最可控，但用户必须先看懂 cgroup 路径，
  而两种常见部署零配置即可判定。留作 Open Question，真有特殊布局再加覆盖键。
- 向上找到第一个无进程的 slice 后写它的 `subtree_control`：那是修改祖先，违背只写自建
  cgroup 的边界，也可能与 systemd 的所有权模型冲突。

### D5: 生命周期与退出清理

`ManagedProgram` 以 `Option<Arc<PreparedSandbox>>` 持有本次运行的句柄（`pre_exec` 闭包借用同一个 `Arc`，直到 `Command` 释放），在自然退出、`stop`、启动失败与 apply 替换时置空，实际清理由 `PreparedSandbox::Drop` 执行一次（幂等，无双重清理）。释放是非阻塞的：叶子 `cgroup.procs` 为空时立即删除；仍有成员时把路径转入进程级、有上限的退休列表（`MAX_RETIRED`），由 supervisor 常规巡检每轮调用 `reap_retired`，仅当 `cgroup.procs` 为空时删除目录。巡检不发送信号、不等待进程、不修改全局 cgroup/systemd，因此派生进程树（包括退出后仍残留的进程组）全部退出后，本次运行的 cgroup 会被清理；该列表独立于 `ManagedProgram` 实例，程序被 remove/替换后仍会继续巡检。列表满时告警并保留目录，内存有界。`apply --restart` 对未变更程序先 `stop()` 再 `spawn()`，避免旧进程被孤立或旧句柄提前释放。

清理失败记录警告，但不将已成功 stop 的程序重新标记为 running，也不影响其他程序。空沙箱不创建 cgroup，也不增加启动握手；不把 cgroup 的存在当作进程存活检测。

分支 cgroup 在 daemon 退出且全部叶子回收后尽力删除；非空时保留——可能仍被另一个 daemon 使用，或留有等待巡检的退休叶子。

### D6: 验证分层，不以宿主权限缺陷伪造通过

- 配置单测覆盖三态字段、内联/section 等价、大小与 CPU 边界、路径校验、哈希与非 Linux 拒绝。
- 纯逻辑单测覆盖 CPU 配额格式、cgroup 路径推导、规则合并、错误映射。
- Linux 内核测试在可创建临时目录且有 Landlock 的环境验证 `r`/`rw`、嵌套覆盖、拒绝白名单外路径、子进程继承与 stdout/stderr。
- cgroup e2e 用与 D4 相同的规则探测分支候选：可用时真跑 cgroup 生命周期（加入先于 exec、派生进程同组、限额读回、内存超限后的退出与重启、stop 清理）；不可用时打印 NOT RUN 及逐级原因，不以跳过冒充通过。
- 向上查找与分支确保的逻辑是纯函数（输入为各候选的路径、`cgroup.procs`、`cgroup.subtree_control` 与可写性），单测用临时目录伪造层级覆盖每个分支，不依赖宿主机的 cgroup 配置。
- 做 Linux/Windows 构建与配置拒绝路径检查；不修改 macOS 等未承诺平台的实现。

## Risks / Trade-offs

- [层级里没有无进程的 cpu+memory 分发点（加固过的宿主；以 PID 1 运行且自身即根组的容器）] → 逐级报告原因并拒绝启动，文档说明分支落点，e2e 显式 NOT RUN。
- [分支规则依赖 systemd / logind 对 slice 的委派默认值] → 规则只读层级现状、不替上层启用任何控制器；上游默认值变化时表现为明确拒绝，而不是静默无限制。
- [多个 daemon 共用同一个 `ak-sandbox` 分支] → 启用控制器幂等；退出时只删空分支；每次建叶子前重新确保分支存在。
- [`pre_exec` 错误难以诊断] → 预建资源、`pre_exec` 只做固定栈写入与固定 ABI 调用（向预打开 `cgroup.procs` 写 PID、`no_new_privs`、`restrict_self`），不设阻塞父握手、不存在握手超时；失败经 exec 错误通道返回并在父进程补上下文，测试覆盖每一步失败。
- [白名单遗漏动态加载器导致程序 exec 失败] → 不隐式放行系统目录，文档提供动态链接程序所需路径示例；启动失败仍走现有退避，不误报为已隔离成功。
- [Landlock ABI 随内核演进，较老内核缺少新权限位] → 首期要求 ABI ≥ 3（`REFER` + `TRUNCATE`），运行时查询 ABI，不足即拒绝启动；未来权限逐项做能力判断。
- [cgroup 内存 OOM 退出码不确定] → 不将 137 硬编码为 OOM；沿用既有退出码/重启策略，后续如需展示 OOM 原因再读 `memory.events` 并定义投影。
- [自然退出后派生进程残留在其他进程组] → 直接子进程回收后，把仍有成员的叶子交给 supervisor 的非阻塞巡检，待 `cgroup.procs` 为空再删除；程序被移除后仍持续巡检。退休列表达到容量上限时告警并保留目录，不无限占用内存。
- [文件白名单不是完整隐私或恶意代码边界] → 文档明确元数据、继承 fd、网络与其他系统接口的边界，不使用“安全容器”宣传。

## 验证记录

2026-12-03 归档前复核：

- 3.3（非 root）：拒绝路径通过——缺 `cpu` 控制器、父组未开 `+memory` 两种拒绝都指明控制器
  与路径，无业务进程运行，临时叶子已清理。限额生效的正路径不可达：`Delegate=` 用户
  scope、用户 service、手工无进程分发组三种布局下，叶子建在 daemon 自身 cgroup 下都在
  同一点被拒，根因见 D4。可行布局（叶子挂在无进程分发组下）已用手工写入验证：
  `cpu.max`/`memory.max` 可写，进程可迁入。修复列入 tasks 第 6 组，3.3 保持未勾，修完重测。
  root 形态未执行（本机无 root）。原始输出与报告在 `/tmp/ak-archive-verify/`（临时目录）。
- 4.3：`cargo test --workspace` 退出 0（626 + 64 + 2 + 3 通过，0 失败）；`cargo build
  --release` 通过；默认 ignored 的真实 daemon 集成套件 6/24，与 sandbox 合入前的 main
  （`6d3ebef`）逐用例相同，属 2026-10-30 之后 CLI 改动遗留的陈旧用例。Windows 目标检查
  见 tasks 4.3 的备注。
- 4.2 的 e2e 在本机仍对 cgroup 生命周期打印 NOT RUN：宿主没有让 daemon 自身 cgroup 向下
  分发的布局，现有探测据此判定无委派。第 6 组会让它改用 D4 的规则探测。

上一轮（合入前）的记录：

- 3.3 未执行：本机 daemon 所在 scope 的 `cgroup.controllers` 只有 `memory pids`，缺 `cpu`，且没有可写的委派子树；未使用 sudo，未修改宿主 `cgroup.subtree_control` 或 systemd。`cpu.max`/`memory.max`、进程树继承与内存超限退出的真实运行仍未在委派环境验证。
- 4.3 已执行最终门禁。`cargo test --workspace --locked` 通过：主 crate 623、xtask 64、bench 2、doc tests 3 通过，39 个真实环境测试 ignored；`cargo build --release --locked` 通过；完整 `cargo run -p xtask -- e2e --no-browser` 在 216.3 秒内通过。Windows 使用本机 Rust 源码和 `-Zbuild-std` 检查 `x86_64-pc-windows-gnu`，仍在未由本 change 修改的 `src/service.rs:868` 因 `Endpoint::default_name()` 不存在而失败；干净 HEAD 同样失败，故任务保持未勾。
- 4.2 的 e2e 在 ABI 11 真内核上跑了文件白名单矩阵与 `file = []`；cgroup 生命周期在缺少委派的宿主机上显式 NOT RUN（能力缺失拒绝路径已实测）。


## Migration Plan

新增字段不影响旧配置。部署先升级单个二进制，未使用沙箱的应用不需要改动；启用沙箱前用 `ak validate` 检查配置，再在目标部署形态验证内核和 cgroup 能力。

回滚只需移除 `sandbox` 声明并按现有 apply 流程重启；若回滚到不理解该字段的旧二进制，则必须先移除声明。无需数据迁移。

已按旧说明配置 `Delegate=cpu memory` 的部署不需要改动：分支规则不依赖它，升级后自动落到最近的合格祖先；该指令可以保留，也可以移除。

## Open Questions

- 是否提供配置键覆盖分支的父级（供特殊布局）？先不做，等真实需求出现。
