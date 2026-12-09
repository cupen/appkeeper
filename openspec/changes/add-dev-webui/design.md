# Design

## Context

代码里已经存在的三层，边界比「前台/后台」清楚得多：

| 层 | 模块 | 与宿主的关系 |
|---|---|---|
| 程序状态机 | `program.rs::ManagedProgram` | 宿主无关；`SpawnMode` 已表达附着形态与停止方式（`stops_by_pid()` 覆盖 `DevDirect` 留在终端前台组的情况），`tick` 里唯一的宿主差异是 `mode != Daemon` 时 `startsecs` 到点即提升 running |
| 编排引擎 | `supervisor.rs::Supervisor` | 单写者命令队列 + 周期 tick + `start_eligible` + 健康任务 + 动作互斥；**已经**不碰控制 socket（`server::bind` 在 `main.rs`）与 `[webui]` 生命周期（`webui_manager_loop` 是独立线程） |
| 宿主入口 | `main.rs::run_daemon_core` / `foreground.rs` | 装配：控制面、metrics sampler、健康线程、信号、退出码 |

`Supervisor` 真正带守护色彩的四件事：`new` 里创建 `log_dir`/`state_dir` 并读
`state.json`；`bootstrap`/`detect` 扫 `app_dir`；`cmd_start`/`cmd_stop` 落盘用户
停止记录；`run` 永续循环 + `shutdown_all` 的 priority 逆序。

`foreground.rs` 重复的是编排（排序启动、依赖等待、健康调度、逆序停止），差异是
策略：全部程序都启动、依赖就绪含健康确认、按启动逆序停止、全部终态即退出、
退出码映射、终端生命周期行。

控制台 `web.rs` 的处理器只依赖 `Arc<Supervisor>`（读状态、入队 `Command`、读
pump 环、`ActionRuns`、`run_context`），`serve` 的优雅关闭已经监视
`SupervisorState.shutdown`——它天生就是「Supervisor 的控制台」，不是「守护的控制台」。

## Goals / Non-Goals

**Goals:**

- 一份编排实现：dev 与 daemon 共用状态机、命令队列、启动/依赖/健康/停止策略判断、
  动作执行与控制台路由；宿主差异只以数据表达。
- 守护零回归：`Host::Daemon` 是默认值，所有既有表达式原样保留。
- dev 行为契约完整保留（零落盘、不注册、stdio 直通、`restart="no"` 首次启动、
  依赖健康门、启动逆序停止、退出码）。
- 控制台默认开启，`--no-webui` / `--no-open` 可退到完全旧行为。

**Non-Goals:**

- 不提供移除应用/程序、apply、pending：dev 没有注册记录与暂存变更。
- 不采集程序输出：`DevDirect`/`DevPrefixed` 不落盘、不建 pump；日志视图留给
  pty/tee 变更。
- 不在 dev 启动 metrics sampler（`/proc` 侧band 线程对 dev 无价值），投影指标
  保持空/零且不伪造。
- 不把 dev 暴露到回环以外；不做 TLS；不复用 daemon `[webui]` 的端口/token。
- 不引入泛型或 trait 抽象（见 D1）；不做动作队列（执行中再调仍 409）。

## Decisions

### D1：一份引擎，宿主是数据；不引入泛型/trait

`web.rs`、`server.rs`、`metrics.rs`、`health.rs` 全部以具体的 `Arc<Supervisor>`
为状态。若把宿主做成泛型参数或 trait 对象，这四处都要泛型化，收益为零（宿主只有
两个，且差异是策略而非行为）。因此：

```rust
pub enum Host { Daemon, Dev }

impl Host {
    pub fn policy(self) -> HostPolicy { … }   // 纯函数，Copy
    pub fn console_mode(self) -> &'static str // "daemon" | "dev"
}

#[derive(Clone, Copy)]
pub struct HostPolicy {
    pub pull_up: PullUp,            // HonorRestartPolicy | Always
    pub deps_ready: DepsReady,      // Running | RunningAndHealthy
    pub persistence: Persistence,   // Disk | Memory
    pub registry: RegistryWatch,    // Scan | None
    pub lifetime: Lifetime,         // Perpetual | UntilAllTerminal
    pub stop_order: StopOrder,      // PriorityReverse | StartOrderReverse
    pub poll_interval: PollInterval // Configured | Fixed(Duration)
    pub program_storage: ProgramStorage // Disk { log_dir, ring_cap } | None
}
```

每个轴是具名枚举而不是布尔：`cmd_start` 里读 `policy.persistence` 就能看出
「这里在决定要不要落盘」，而不是猜 `if ephemeral` 的语义；新增第三个宿主（例如
测试宿主）只需填一张表。`Supervisor` 只存 `host: Host`，策略按需
`self.host.policy()`（纯计算，无缓存、无第二真相）。

### D2：构造路径按 `Persistence` 分流，`new` 签名不变

```rust
impl Supervisor {
    pub fn new(config, config_dir) -> Result<Arc<Self>>       // = new_for(Host::Daemon, …)
    pub fn new_for(host, config, config_dir) -> Result<Arc<Self>>
    pub fn bootstrap_resolved(&self, app: ResolvedApp) -> Result<()>
}
```

`new` 保持原签名，既有测试与调用点零改动（`Supervisor::new(DaemonConfig::default(), &dir)`
在测试里被直接使用）。`new_for` 里目录创建、`state.json` 迁移与读取只在
`Persistence::Disk` 下执行；`Persistence::Memory` 下 `state_dir` 记为空路径，
`cmd_start`/`cmd_stop` 仍维护内存中的 `user_stopped`（`unless-stopped` 与手动
停止语义需要），但跳过 `save_user_stopped`——「不写盘」由策略表达，而不是靠
调用点自觉。

`bootstrap_resolved` 取代 dev 的自建装配：插入一条 `AppRecord`（name/path/desc/
priority，path 为声明文件路径）与全部程序（按 `policy.program_storage` 决定
log_dir 与 ring 容量、按 `host` 决定 `SpawnMode` 与逐行前缀 handler），然后
`sync_health_tasks()` + `start_eligible()`。它不触碰 `app_dir`、不写
`file_stamps`、不产生 pending。渲染仍在入口（`main.rs::dev_cmd`）完成，引擎不
解析 TOML。

### D3：策略落在判断点，不落在分支森林

- `start_eligible`：`pull_up` 决定是否套用 `restart.pulls_up(user_stopped)`
  （dev 恒 `Always`，即 `restart = "no"` 也首次启动）；`deps_ready` 决定依赖
  就绪条件（dev 要求 `Running && health_confirmed`，守护只要求 `Running`）。
  两处都是「取策略 → 判定」，不复制循环。
- `run`：`registry` 决定是否周期 `detect`；`lifetime` 决定终止条件；`poll_interval`
  决定 tick 节奏（dev 固定 50ms，保持既有手感与 Ctrl+C 响应；守护用
  `monitor_interval`）。命令唤醒仍走 `Condvar`，dev 因此比旧前台循环更及时。
- 停机：`stop_order` 决定顺序。`SupervisorState` 增加 `start_order: Vec<String>`
  （spawn 成功即追加，两个宿主都记；守护不改用它，行为不变），dev 在信号/fatal
  下按 `start_order` 逆序停止，守护保持 `shutdown_all` 的 priority 逆序 + 名称序。
- 健康：把 `main.rs` 里守护的健康线程下沉为 `supervisor::spawn_health_checker(sup)`
  共享 helper（`checker_loop` + `record_health` + `Command::HealthRestart`），dev
  不再有 `drain_health`。dev 因此与守护共享 `restart_on_unhealthy` 的重启路径。

### D4：`run` 返回事实，宿主赋予含义

```rust
pub enum RunOutcome { Shutdown, AllTerminal, Fatal }
pub fn run(self: &Arc<Self>) -> RunOutcome
```

`AllTerminal`（仅 dev 生命周期）：所有程序处于 `Exited`/`Fatal`——被控制台
`stop` 的 `Stopped` 不算终态，dev 保持运行以便再次 `start`。`Fatal`：任一程序
fatal，引擎先按策略停机顺序停止其余程序再返回。守护调用方忽略返回值，循环与
`shutdown_all` 流程不变。

退出码是宿主策略，留在 `foreground.rs`：复用既有纯函数 `summarize_exit`（单程序
透传 / 信号 128+n、多程序全 expected 为 0、否则 1、fatal 1、信号 130），输入改读
`SupervisorState.programs` 的 `last_outcome` / `exit_codes` / `fatal`；信号标志由
dev 自己的 handler 记录（`FOREGROUND_SIGNALS` 置标志 + `sup.request_shutdown()`），
`run` 返回后据此选 130。

### D5：表现层留在宿主，引擎不产出终端文本

dev 的终端契约（`[名] starting (pid …)`、`restarting (cause)`、`fatal: …`、
`unhealthy`、逐行前缀、状态行不混入程序 stdout）由一个 **渲染线程** 负责：每
50ms 读 `sup.state`，按程序 diff `state` / `pid` / `fatal_reason` /
`last_outcome` 并打印。它只读、策略无关，因此不需要引擎事件系统；逐行前缀仍由
`ManagedProgram` 的 line handler 承担（`DevPrefixed`）。

瞬时信号无法靠 50ms 轮询采样：`unhealthy` / `restarting (unhealthy)` 的标志在
`stop()` 与程序退出时都会于持锁期间被清掉。因此 `ManagedProgram` 新增两个
**单调计数** `health_trips` / `health_restarts`，渲染线程按增量重建
`unhealthy` 与 `restarting (unhealthy)` 两行；`exited` 与重试行由既有
`total_exits` 的增量重建（≥2 次尝试时补齐漏掉的重试行）；`stopping` 在
live → `Stopped` 转换时按 `start_order` 逆序合成，与停机顺序一致。

相比旧的「循环内 emit」，渲染线程在 `stop()` 阻塞循环期间仍能及时反映状态
（读锁不受循环阻塞影响），保真度不降。事件环（`VecDeque<Transition>`）留作
follow-up：等控制台需要事件流时再引入，届时渲染线程与 WS 可共用同一来源。

### D6：控制台零分叉，差异是一层能力门

dev 直接 `web::serve(sup, "127.0.0.1:0", token, lifecycle, Some(bound_tx))` +
`build_router`（同一份处理器）。差异只有三处：

1. `GET /api/mode`（免凭据，与 `/api/health` 同列）→ `sup.host().console_mode()`。
2. **能力门中间件**（仅 `Host::Dev` 挂载）：一张显式表把宿主不具备的端点映射到
   状态码，处理器本身不感知宿主：

   | 端点 | dev 响应 | 理由 |
   |---|---|---|
   | `POST /api/apps/{name}/remove`、`POST /api/programs/{name}/remove`、`POST /api/apply`、`GET /api/pending` | 403 + 「dev 宿主不支持」 | 依赖注册表/暂存变更 |
   | `GET /api/programs/{name}/logs` | 404 | dev 无日志源（资源不存在，而非无权） |

   403 与 404 的区分是刻意的：前者是「这个宿主做不到」，后者是「没有这个东西」。
   WS 的 `subscribe` 帧在 dev 下落到空 ring，不产生日志帧，无需特殊处理。
3. 投影取值（见 D7）。

`serve` 的 bound 回报改为 `listener.local_addr()`（固定端口时与原值等价），
`127.0.0.1:0` 才能拿到真实端口；`webui_manager_loop` 不参与 dev，dev 自己起一个
`webui` 线程并在 `run` 返回后 join（3s 上限，与 `WS_LIVE_DRAIN` 语义一致）。
token 用 `web::generate_console_token()`，每次运行随机、仅内存；URL 由
`webui_open::open_url` 打开（从中抽出，去掉 sudo 交接——dev 已在入口拒绝提权）。

dev 的打开走 `StdioInheritance::Silent`（启动器 stdin/stdout/stderr 三路都置
`/dev/null`），`ak webui` 保持 `Inherit`：图形会话下启动器会往 stdio 打印
（如 `Opening in existing browser session.`），这些输出 MUST NOT 污染 dev 的
stdio（单程序直通与状态行都在同一台终端上）。启动失败仍按退出码检测，只告警一次，
退出码不变。

### D7：投影与动作上下文按宿主取值，只说真话

`daemon_info`、`program_config_path`、`app_config_path` 已经拿到 `&Arc<Supervisor>`，
按 `sup.host()` 取值即可，不新增字段：

- dev：`socket = "dev (in-process)"`（不暴露控制面端点）、`config_source` = 声明
  文件路径、`apps` = 内存 app 数、`managed_by = None`、`pending` 为空、指标字段
  `None`/零（不伪造）。
- `program_config_path` / `app_config_path` 在 dev 返回声明路径（不指向
  `app_dir`）。

前端侧的模式探测由独立的 `fetchMode()` 完成：**裸 `fetch`** + `same-origin`
凭据，不经 `apiFetch`——换票前控制台尚无 token，走 `apiFetch` 会让探测本身触发
凭据门。store 缺省 `daemon`（探测未完成即按 daemon 渲染），非 2xx、网络失败、
缺字段或未知值一律回落 `daemon`；`ConsoleSnapshot` 增加 `mode` 字段随快照发布，
视图层只订阅快照，不各自探测。

动作上下文从自由函数 `run_context(&SupervisorState)` 改为
`Supervisor::action_context()`——它同时需要状态与宿主，是唯一需要知道
「dev 没有 daemon socket/log_dir/app_dir」的地方：

- `daemon_pid = std::process::id()`（dev 进程即宿主），`daemon_socket` /
  `daemon_log_dir` / `daemon_app_dir` 为空；`apps` 用声明的 `[app] name`（如有）
  → 声明路径；`programs` 由状态快照生成（pid / state / app / work_dir /
  log_dir，dev 的 log_dir 为空）。

`execute_custom_action` 本身不动：同一 `ActionRuns` 互斥、同一 worker 线程、
`action::execute`、同一 `ActionResult` 形状。

### D8：动作输出的可见性

`action::execute` 已经把完整输出写进 `log`（`info!`），响应携带 ≤4000 字节尾部。
dev 宿主没有 daemon 日志文件，因此：控制台的动作结果面板是主要呈现；终端侧在
`ak dev -v` 时可见完整输出（dev 仅在 `-v`/`RUST_LOG` 时初始化 logger，既有
行为）。本版**不**为「把动作输出回显到 dev 终端」新增接缝——那需要引擎回调，
收益是纯展示；列为 follow-up。

dev 无控制面：动作里写 `ak restart` 会打到不存在的守护进程。规范明确禁止该
依赖，「构建后重启」= 跑 `build` 动作 + 点控制台重启（同一 `Command::Restart`
路径）。

### D9：测试策略（改动落在守护核心，所以顺序即防线）

1. **基线门禁**：改动前先跑 `cargo test --workspace` + `cargo run -p xtask -- e2e`
   记录结果；profile 引入后逐项复查（`/v1` 投影、命令语义、reload/webui 生命周期、
   日志契约）。
2. **策略轴表驱动单测**：`(Host, 状态) → 判定`，覆盖 `pull_up`、`deps_ready`、
   `stop_order`、`lifetime`、`persistence`（构造后目录不存在、stop/start 后仍不
   存在）。
3. **不变量测试**：dev 跑完一次 start/stop/restart/动作后，声明目录、`app_dir`、
   `state_dir`、`log_dir` 无新增文件（对 `Persistence::Memory` 的端到端断言）。
4. **形状一致性测试**：dev 与 daemon 的 `StatusDoc` / `ProgramInfo` /
   `ActionResult` 走同一 serde 类型，测试断言字段集合一致、dev 特有取值符合 D7。
5. **dev 宿主行为回归**：既有 `tests/foreground_dev.rs` 必须原样通过（stdio
   直通、前缀、退出码矩阵、零落盘、信号逆序停止）。
6. **dev 控制台 e2e**：换票 → `/api/overview` → `/ws` 首帧 → stop/start → 动作
   （断言 `ActionResult`）→ remove/apply 403、logs 404 → 结束后无残留文件。
7. **前端**：`/api/mode` 三态（dev / daemon / 失败）下入口收敛的组件测试。

### D10：明确留给后续变更的东西

- 事件环（`VecDeque<Transition>`）+ 控制台事件流，替换渲染线程的 diff。
- 程序输出采集（pty/tee）以提供 dev 日志视图。
- 「动作完成后自动重启」的一等公民串联（当前是动作 + 重启两步）。
- dev 下的 metrics sampler（CPU/RSS 投影）。

## Risks / Trade-offs

- **守护核心回归**：所有守护表达式保持原样，策略只在判定点取值；基线门禁 +
  既有单测/e2e 覆盖 `/v1`、注册表、reload、日志契约。缓解：dev 接线放在最后，
  且 dev 侧不新增编排/动作实现。
- **行为向守护对齐的两处**：`stop` 已停止程序幂等成功；显式 `start` 不因依赖
  未就绪而拒绝。前者比原计划更宽松，后者比原计划更宽松——都写进规范并在
  README 说明，避免「dev 特有规则」继续堆积。
- **动作输出在 dev 终端默认不可见**：需 `-v` 或看控制台面板（D8）。可接受，
  因为控制台正是本次要提供的主界面。
- **`stop()` 阻塞循环**：`stop_timeout` 内 tick 与 WS 心跳延迟，与守护同源；
  渲染线程不受影响（D5）。
- **本机端口与 token**：只绑回环、系统分配端口、随机 token、仅内存会话；URL 只
  打印到当前终端；MUST NOT 绑通配地址。
- **控制台可执行声明命令**：与守护控制台同权，动作本就是用户自己声明的 shell；
  回环 + 每次运行随机 token。
- **默认开启改变既有行为**：脚本若解析 stderr 会看到新 URL 行；`--no-webui`
  提供完全旧行为，程序输出与退出码不变。
- **服务器线程拖住退出**：join 有 3s 上限，超时直接结束线程，不影响退出码。

## Migration Plan

无数据迁移、无协议变更。默认启用控制台；不需要的用户/脚本加 `--no-webui`。
`Host::Daemon` 是默认值，回滚只需移除该变更（无持久化状态）。
