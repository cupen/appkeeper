# Design

## Context

- 见 `proposal.md`（Why / What）。当前实现要点：
  - `SpawnMode` 有四种：`Daemon`（管道 + 独立组）、`DevPrefixed`（多程序，管道 +
    `[名] ` 前缀 + 独立组）、`DevCaptured`（控制台开启的单程序，管道 + pump 原始
    回显，但**与 ak 共用终端前台组**，按 pid 停）、`DevDirect`（`--no-webui` 单程序，
    继承 stdio，按 pid 停）。`own_process_group()` 只对 daemon/prefixed 为真。
  - `ManagedProgram::stop` 对单程序只给 pid 发 SIGTERM、只 `try_wait` 直接子进程；
    组形态先对组 SIGTERM、超时后 `killpg(SIGKILL)`，但从不等待组内清空。Windows
    每程序有 `JobHandle`（`KILL_ON_JOB_CLOSE`），句柄丢弃即杀树，但没有等待归零。
  - `finish_child`（自然退出）直接进入退出/重启/终态路径，不处理组内残留；Unix
    与 Windows 在此处行为不对称（Windows 丢 job 杀树，Unix 放任）。
  - `pump::start` 已支持 `FileSink::{Disk,None}` 与 `EchoMode::{None,Raw,Prefixed}`；
    dev 形态固定 `FileSink::None`。`Host::Dev` 的 `program_storage = None` 写死；
    ring 容量由在途变更 `byte-budget-log-buffer` 改为每程序字节预算
    （`daemon.log_buffer_size` / `log.buffer_size`），本设计沿用该预算接口，不重新
    定义缓冲语义。
  - dev 的声明解析把含轮转字段的 `log` 表记为 `ignores_log_table`，`main.rs` 打印
    “`log` 表被忽略、不写日志文件”；dev 日志目录不存在（`DaemonConfig::default()`
    的 `log_dir` 不使用）。
  - `foreground::install_stop_signals` 收到信号只置 `signalled` 位并
    `request_shutdown()`；`Supervisor::run` 退出时按宿主策略逆序 stop。
  - Windows 浏览器启动 `start "" "<url>"` 已在当前代码修复，不属于本变更。

## Goals / Non-Goals

**Goals:**
- 进程树回收语义在 `ManagedProgram` / `platform` 共享核心实现，daemon 与 dev 同一
  套停止等待与自然退出清理；运行期零 `/proc` 扫描。
- 单程序终端形态（pTty）与 dev 日志落盘都接入同一 pump；dev 与 daemon 的日志
  管线、轮转、webui 日志视图只差目录与默认 `log.file`。

**Non-Goals:**
- 自定义 action 子进程、脱离进程组的后代（`setsid`/`setpgid`）的追踪；
- cgroup 作为跨平台进程树原语（非 root dev 不可依赖）；
- 重新定义内存环形缓冲的容量/淘汰（在途 `byte-budget-log-buffer` 负责）；
- daemon 的 `log_dir` 默认值、日志文件名与轮转默认值（保持不变）。

## Decisions

### D1 进程树 = 进程组 / 作业对象，等待用内核探针

- 所有程序（含 dev 单程序）都拥有自己的进程组（Unix `process_group(0)` 或
  pty/session）与 Windows Job Object（`KILL_ON_JOB_CLOSE`，附加子进程）。
- `platform` 新增两个原语：
  - Unix `group_alive(pgid) -> bool`：`kill(-pgid, 0)`；返回 `ESRCH` 即组已空，
    `0` 或 `EPERM` 视为仍有成员。判定是单次 syscall，O(1)。
  - Windows `JobHandle::terminate()`（`TerminateJobObject`）与
    `JobHandle::wait_empty(timeout)`（`WaitForSingleObject`，作业内活动进程数归零
    时句柄 signaled）。
- 停止算法（`ManagedProgram::stop`，Unix）：
  1. `killpg(pgid, SIGTERM)`（组模式与单程序同一路径，`stops_by_pid` 删除）；
  2. 循环直到 `deadline = now + stop_timeout`：`child.try_wait()` 回收直接子进程，
     且 `group_alive(pgid) == false`；两者同时成立即结束；
  3. 未清空 → `killpg(pgid, SIGKILL)`（并 `child.kill()` 兜底）→ 等待直接子被回收
     且组空，强制阶段封顶 5s；仍不空则记录告警并继续；
  4. 进入 `Stopped`，记录是否使用强制终止；释放 job/sandbox/pump。
  Windows 对应：`TerminateJobObject` → `child.kill()`/`wait` → `job.wait_empty(5s)`
  （优雅阶段在 Windows 上本来就是直接终止，保持现状）。
- 自然退出（`finish_child`）：先记下退出结果；若 Unix 组仍非空 / Windows job 仍有
  活动进程，则按同一顺序清理（TERM → 等组空 ≤ `stop_timeout` → KILL → 等空 ≤ 5s；
  Windows 直接 terminate + wait_empty），随后才进入退出/重启/终态判定。
- 备选否因：运行期采样 `/proc` 有持续开销且缺内核保证；subreaper 是进程级副作用、
  需自建收尸并与 `std::process::Child` 抢 status；cgroup 对非 root dev 不可用。

**已知边界**：只有 `kill(-pgid, 0)` 返回 `ESRCH` 才算组空；组内残留僵尸在 init/子
reaper 回收前会让探针返回“仍存活”，5s 强制上限兜住病态情形（告警后继续）。

### D2 单程序直通双形态：终端 pty / 非终端管道

- 删除 `DevDirect` 与 `DevCaptured`，收敛为 `SpawnMode::{Daemon, DevSingle,
  DevPrefixed}`（或等价三形态），**不再按 `--no-webui` 切换**；`DevSingle` 在
  `spawn()` 时按 `ak dev` 自身 stdin 与 stdout 是否都是终端决定形态：
  - **终端形态（pty）**：分配 pty pair，子进程经 pty slave 启动，成为新 session /
    进程组首进程（slave 是其控制终端）。`ak dev` 把自身终端置于非规范、无回显、
    保留 `ISIG` 的模式，转发输入字节与 `SIGWINCH` 窗口尺寸；`Ctrl+C` 由终端以
    SIGINT 送达 `ak dev`（见 D4），再由 `ak dev` 转发给程序组。子进程输出从 master
    读出，原样写到 `ak dev` stdout 并送入日志泵（pump）。
  - **非终端形态（管道）**：`stdin` 继承、`stdout/stderr` 管道 + `process_group(0)`；
    pump 的 `EchoMode::Raw` 把字节原样写到 `ak dev` 的 stdout/stderr，同时进 ring
    与文件 sink。
- pty 把 stdout 与 stderr 合并为单一终端流：采集与落盘归入该程序的 `out` 流（
  `{name}.out.log`），`err` 流为空。这是终端语义的必然结果（daemon/多程序管道形态
  仍分两流）。
- pty 分配/转发倾向用 `portable-pty`（Linux `openpty` + Windows ConPTY）；但子进程
  的启动必须保留现有 `pre_exec` 限制链（`setuid/setgid/umask`、Linux `landlock`、
  cgroup 克隆）。因此在 Unix 上 pty 只负责分配与 master/slave 转发，子进程仍由
  `ManagedProgram` 的统一 spawn 路径创建（`pre_exec` 中 `setsid` + `TIOCSCTTY` +
  dup slave 到 0/1/2）；若 `portable-pty` 不暴露所需 slave 句柄，则用其底层
  `libc::openpty` 等价实现。Windows 无 `pre_exec`，直接走 ConPTY spawn 并把 Job
  Object 关联到子进程 pid。
- `ManagedProgram` 的子进程句柄抽象成统一接口（`try_wait`/`kill`/`id`）：普通
  `std::process::Child` 与 pty child 各一个实现；`ExitStatus` 的 `code`/`signal`
  提取保持不变（单程序退出码透传/128+n 依赖它）。
- 备选否因：`tcsetpgrp` 移交前台组会让 `ak dev` 收不到 Ctrl+C 且无法捕获输出；
  继续按 `--no-webui` 分形态与“日志/控制台一致”目标冲突。

### D3 日志管线统一与 `log.file`

- `LogOptions` 增加 `file: Option<bool>`（与 `max_size`/`keep`/`buffer_size` 同样
  逐字段分层合并）。解析结果带入 `ResolvedProgram`；宿主默认在 `HostPolicy` 上
  表达：`default_log_file` = daemon `true` / dev `false`。生效值
  `file.unwrap_or(policy.default_log_file)` 决定 `FileSink`：
  - `true` → `FileSink::Disk { log_dir, max_size, keep }`；
  - `false` → `FileSink::None`（ring 与终端回显照常）。
- 日志目录来源：
  - daemon：保持 `resolve_path(daemon.log_dir, config_dir)`；
  - dev：`{声明文件所在目录}/.appkeeper/logs/`，仅在 `file = true` 且有输出时由
    pump 创建（`FileSink::Disk` 懒建目录），不触碰 daemon 的 `log_dir`。
- pump 是所有形态的唯一入口：
  - `Daemon`/`DevPrefixed`：现有两路管道；
  - `DevSingle` 管道形态：`EchoMode::Raw` + 对应 `FileSink`；
  - `DevSingle` pty 形态：master 读出的一路字节流按 `EchoMode::Raw` 写终端并进
    `out` ring/文件，按行切分供 ring/订阅（与现有 pump 行语义一致）。
- ring 容量沿用 `byte-budget-log-buffer` 的接口（`effective_log_buffer_bytes` /
  `log_buffer_size` / `log.buffer_size`），dev 不再固定最小容量。
- 删除 `ignores_log_table` 字段与 `main.rs` 的“log 表被忽略”提示；`log` 表在 dev
  与 daemon 走同一解析/校验。webui 日志查看/订阅读 ring，因此自动获得 dev 内容，
  与是否落盘无关。
- `HostPolicy::program_storage` 不再作为“写不写盘”的固定宿主开关：改为
  `default_log_file` + 程序级 `file` 组合决定；dev 的 daemon `log_dir` 解析不参与。

### D4 信号转发与退出码

- dev 信号入口（`foreground::install_stop_signals`）在置 `signalled` 并
  `request_shutdown` 之前，先把 `SIGINT`/`SIGQUIT` 转发给当前活着的程序的进程组
  （遍历 `Supervisor` 状态取各程序当前组 id，逐个 `killpg`，非阻塞）。pty 形态下
  终端 SIGINT 只到 `ak dev`，这一步还原“终端同时送达子进程”的既有体验；随后
  `Supervisor::run` 的逆序停止仍以 TERM 为优雅请求，直到整树清空。
- 退出码映射不变：信号停机 130；单程序透传/128+n；多程序/ fatal 规则不变。
- 终端模式恢复：`ak dev` 退出前（正常、信号、错误路径）恢复自身终端 termios，
  避免终端停在非规范模式。

### D5 自然退出清理的阻塞边界

- `finish_child` 在监督循环内运行，清理会同 `stop` 一样同步等待（上限
  `stop_timeout` + 5s）。缓解：先探 `group_alive`/job 状态，仅残留时进入等待；
  常规程序退出后组立即为空，不产生额外延迟。若未来发现长时间阻塞影响命令响应，
  可把清理改为独立状态而非本次范围；当前接受与 `stop` 一致的同步语义。

### D6 与在途变更 `byte-budget-log-buffer` 的协调

- 两者都改 `configuration`：在途变更改 `app 配置` 与 `log-management` 的“环形
  缓冲与日志查询”；本变更新增独立 requirement（`log.file`）并改“输出捕获/按大小
  轮转”。`app 配置` 中 `log` 字段清单（`max_size`/`keep` + 在途 `buffer_size` +
  本变更 `file`）在两者归档时需合并，设计上以各自 requirement 的独立定义为准，
  实现时一次性把三个字段写进 `LogOptions` 与校验。

## Risks / Trade-offs

- [pty 改变终端行为（原始模式、窗口尺寸、TUI）] → 仅在 stdin/stdout 都是终端时
  启用；转发路径用 `portable-pty` 的 winsize 接口并订阅 `SIGWINCH`；退出路径恢复
  termios；验收覆盖 TUI 型交互（如 `stty`/`cat`/窗口尺寸查询）。
- [pty 启动丢失 `pre_exec` 限制（身份/umask/landlock/cgroup）] → 子进程仍走
  `ManagedProgram` 的统一 spawn + `pre_exec`（D2），pty 只提供 slave/master；用单测
  锁住 sandbox/identity 场景在 pty 形态同样生效。
- [组空探针把僵尸算作存活导致停产延迟到 5s] → 直接子进程由 `try_wait` 即时回收；
  孙进程僵尸由 init 尽快回收；5s 强制上限避免挂死；告警可诊断。
- [自然退出清理阻塞监督循环] → 仅残留时触发；上限有界；记录为 D5 已知取舍。
- [Windows ConPTY/Job 行为与 Linux 契约偏差] → Windows 无 `pre_exec` 与 POSIX 信号，
  保持既有“直接终止作业”的语义；为 `JobHandle::wait_empty` / Job 终止补单测与
  Windows CI 编译检查；pty 形态的 Windows 交互留给 e2e 人工/条件覆盖。
- [`log.file = false` 与轮转键并存被误判为配置错误] → 校验明确接受，只在运行时
  忽略轮转；配置单测覆盖。
- [旧 `DevDirect` 与 `--no-webui` 行为变化（不再继承 stdio，统一经 pty/管道）] →
  符合“日志与形态一致”目标；foreground-run 规范与 e2e 同步改写，行为差异在
  proposal/README 说明。

## Migration Plan

1. 先在共享核心落地（`platform` 原语、`ManagedProgram::stop`/`finish_child` 整树
   等待、Windows job 等待），用单测锁住 daemon 与现有 dev 形态行为不回归。
2. 引入 `log.file`（配置/解析/校验/分层默认）与 `FileSink` 决策，让 daemon 默认
   行为完全不变；再切 dev 的日志目录与忽略逻辑。
3. 收敛 `SpawnMode`、接入 pty 双形态与信号转发；删除 `DevDirect`/`DevCaptured`
   分支与其单测，补 pty/非 tty/多程序/日志/自然退出/孙进程场景测试。
4. 更新 e2e 与文档（README/AGENTS、`ak dev` 帮助文本）；跑全量验收。
- 回滚：各步骤可独立回退（配置键与形态选择都有默认值，删除新键即回到旧行为；
  进程树等待不改变正常退出路径）。
