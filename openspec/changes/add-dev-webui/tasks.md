# Tasks

> 顺序即防线：守护核心的改动必须先有基线，再引入策略轴，最后才接 dev。
> 任何一步失败都应停在上一步，而不是带着半成品宿主继续。

## 0. 基线门禁（不改代码）

- [x] 0.1 记录改动前的守护基线：`cargo test --workspace`、`cargo run -p xtask -- e2e`（含浏览器段与 bench firehose 冒烟），保存输出作为对照。验证：两套命令均通过；失败项先修/先记，不进入后续任务。

## 1. 宿主与策略轴（纯新增，守护默认不变）

- [x] 1.1 在 `src/supervisor.rs` 增加 `Host::{Daemon, Dev}`、`HostPolicy` 与具名轴枚举（`PullUp`、`DepsReady`、`Persistence`、`RegistryWatch`、`Lifetime`、`StopOrder`、`PollInterval`、`ProgramStorage`），`Host::policy()` 为纯函数；`Supervisor` 增加 `host: Host` 字段与 `pub fn host(&self)`。`Supervisor::new` 行为与签名不变（= `Host::Daemon`）。验证：新增表驱动单测 `(Host, 状态) → 判定`；`cargo test --workspace` 全绿。
- [x] 1.2 `SupervisorState` 增加 `start_order: Vec<String>`，spawn 成功即追加（两个宿主都记，守护不使用）。验证：单测断言重复 start 不产生重复条目、守护停机顺序不变。

## 2. 构造与装载

- [x] 2.1 `Supervisor::new_for(host, config, config_dir)`：`Persistence::Disk` 走既有目录创建/迁移/`state.json` 读取；`Persistence::Memory` 跳过全部副作用且 `state_dir` 为空路径。`cmd_start`/`cmd_stop` 在 `Memory` 下仍维护内存 `user_stopped` 但跳过 `save_user_stopped`。验证：单测断言 dev 构造后 `log_dir`/`state_dir` 不存在、stop/start 后仍不存在、内存标记生效。
- [x] 2.2 `Supervisor::bootstrap_resolved(app: ResolvedApp)`：插入一条 `AppRecord`（path 为声明路径）与全部程序（`program_storage` 决定 log_dir 与 ring 容量，`host` 决定 `SpawnMode` 与逐行前缀 handler），`sync_health_tasks()` + `start_eligible()`；不扫 `app_dir`、不写 `file_stamps`、不产生 pending。验证：单测断言按 priority/依赖启动、`app_dir` 未被读取。

## 3. 策略接入循环

- [x] 3.1 `start_eligible` 改为按 `policy.pull_up` / `policy.deps_ready` 判定，判定点不复制循环。验证：单测覆盖 dev（`restart="no"` 首次启动、健康未确认时依赖等待）与 daemon（既有门槛）两侧。
- [x] 3.2 `run` 按 `policy.registry`（跳过 `detect`）、`policy.poll_interval`（dev 固定 50ms，守护用 `monitor_interval`）、`policy.lifetime` 终止；返回 `RunOutcome::{Shutdown, AllTerminal, Fatal}`；`Fatal` 时按 `policy.stop_order` 停止其余程序（dev 用 `start_order` 逆序，守护保持 `shutdown_all`）。被控制台 stop 的 `Stopped` 不算终态。验证：单测覆盖三条 outcome、dev 停止顺序为启动逆序、守护顺序与基线一致；守护调用方忽略返回值。
- [x] 3.3 健康线程下沉为 `supervisor::spawn_health_checker(sup)` 共享 helper（`checker_loop` + `record_health` + `Command::HealthRestart`），`main.rs` 与 dev 共用；删除 `foreground.rs` 的 `spawn_health_checker`/`drain_health`。验证：守护健康用例不回归；dev 侧 `restart_on_unhealthy` 走同一命令路径。

## 4. 动作上下文与投影取值

- [x] 4.1 自由函数 `run_context(&SupervisorState)` 改为 `Supervisor::action_context()`（唯一需要同时知道状态与宿主的地方），更新 `server::execute_custom_action` 调用点；dev 分支：`daemon_pid = std::process::id()`、`daemon_socket`/`daemon_log_dir`/`daemon_app_dir` 为空、`apps` 用 `[app] name → 声明路径`。验证：单测断言 `${daemon.pid}`/`${daemon.socket}`/`${program.<n>.pid}`（含停止程序为空串）取值；守护用例不回归。
- [x] 4.2 `daemon_info` / `program_config_path` / `app_config_path` 按 `sup.host()` 取值：dev 的 `socket = "dev (in-process)"`、`config_source` = 声明路径、`apps` = 内存 app 数、`managed_by = None`、指标为空/零、`pending` 空、程序 `config_path` 为声明路径。验证：形状一致性测试——dev 与守护的 `StatusDoc`/`ProgramInfo` 字段集合一致，dev 特有取值符合预期。

## 5. dev 宿主接线

- [x] 5.1 收缩 `src/foreground.rs`：删除自有 tick/排序/依赖/健康/停止循环；保留提权拒绝、`summarize_exit`（输入改读 `SupervisorState.programs`）、信号安装（`FOREGROUND_SIGNALS` 置标志 + `sup.request_shutdown()`）与退出码映射（单程序透传/128+n、多程序全 expected 0、否则 1、fatal 1、信号 130）。验证：既有 `tests/foreground_dev.rs` 与 `foreground` 单测原样通过。
- [x] 5.2 终端渲染线程：每 50ms 读 `sup.state`，按程序 diff `state`/`pid`/`unhealthy`/`fatal_reason`/`last_outcome` 打印既有格式的状态行（只读、策略无关），前缀输出仍由 `ManagedProgram` line handler 负责；状态行不混入程序 stdout。验证：单测/集成断言四类状态行格式、stdio 直通不受影响、`stop()` 阻塞期间仍能及时反映状态。
- [x] 5.3 `main.rs::dev_cmd` 启动序列：提权拒绝 → 声明发现与渲染（内存）→ `Supervisor::new_for(Host::Dev, DaemonConfig::default() 或 -c 的 app-default, dir)` → `bootstrap_resolved` → `spawn_health_checker` → 控制台（见 6）→ 信号 → `sup.run()` → 退出码。dev 不启动 metrics sampler、不绑定控制 socket。验证：`tests/foreground_dev.rs` 覆盖零落盘、不触达注册表、退出码矩阵。

## 6. 控制台

- [x] 6.1 `src/web.rs` 增加 `GET /api/mode`（免凭据）返回 `sup.host().console_mode()`；`serve` 的 bound 回报改为 `listener.local_addr()`（固定端口时与原值等价）。验证：路由单测断言两个取值与端口回报；既有 auth 用例不回归。
- [x] 6.2 能力门中间件（仅 `Host::Dev` 挂载）：`POST /api/apps/{name}/remove`、`POST /api/programs/{name}/remove`、`POST /api/apply`、`GET /api/pending` → 403 + 「dev 宿主不支持」；`GET /api/programs/{name}/logs` → 404；处理器本身不感知宿主。验证：单测断言五个端点状态码且不改变状态；守护路由不挂门。
- [x] 6.3 dev 控制台生命周期：`web::generate_console_token()` → `web::serve(sup, "127.0.0.1:0", token, lifecycle, Some(bound_tx))` 线程 → 用实际地址拼 `?token=` URL → 打印 `ak: dev webui: <url>` → 按旗标 `open_url`（从 `webui_open.rs` 抽出，无 sudo 交接）→ `run` 返回后 3s 内 join。绑定/打开失败只告警，退出码不变。验证：`tests/foreground_dev.rs` 覆盖 `--no-open`（有 URL）、`--no-webui`（无监听/无 URL）、无图形会话跳过打开。
- [x] 6.4 `Cmd::Dev` 新增 `--no-webui` / `--no-open`（正交），更新 `dev_after_help`。验证：`main.rs` 单测解析旗标与默认值；`ak dev --help` 含说明。

## 7. 前端模式收敛

- [x] 7.1 启动读取 `/api/mode`（`lib/api.ts` + `lib/store.ts` + `lib/types.ts`）并保存 `mode`；失败/未知按 `daemon`。验证：`webui` 单测覆盖 dev/daemon/失败三态。
- [x] 7.2 dev 模式：保留启停/重启、行快捷操作、自定义动作与动作结果面板；隐藏 App/散装程序移除、pending/apply 与日志查看（详情页改为「dev 模式不采集程序输出」说明）；顶部 `DEV` 标识；凭据门提示改为 `ak dev` 终端。验证：`pnpm exec tsc --noEmit && pnpm test && pnpm build`，组件测试断言 dev 保留动作入口、不出现移除/apply、daemon 不回归。

## 8. 集成验证与回归

- [x] 8.1 守护回归：与 0.1 基线逐项对比 `cargo test --workspace`、`cargo run -p xtask -- e2e`；重点复查 `/v1` 投影、命令语义（start/stop/restart/apply/remove/adhoc）、reload 与 webui 生命周期、日志轮转契约。
- [x] 8.2 dev 控制台 e2e：`ak dev --no-open` 启动短生命周期程序 → 解析 stderr URL → 换票 → `/api/overview` → `/ws` 首帧 → `stop`/`start`（断言状态与新 pid）→ 执行声明动作（断言 `ActionResult` 字段）→ remove/apply 403、logs 404 → 结束后无残留文件。验证：`cargo run -p xtask -- e2e`。
- [ ] 8.3 全量：`cargo test --workspace`、`pnpm exec tsc --noEmit && pnpm test && pnpm build` 后 `cargo build --release`；`openspec validate add-dev-webui` 通过（仅长需求块 warning 可接受）；Windows cfg 路径（`cmd /C`、浏览器 `start`、命名管道无关）无警告。

## 9. 文档

- [x] 9.1 `README.md` 开发模式一节：复用同一 Supervisor、默认控制台与两个旗标、控制与动作能力、日志限制与 `-v`、URL 位置、动作内不得依赖 `ak` 控制命令、`stop` 幂等与显式 `start` 不受依赖门限制。验证：按文档在临时目录执行 `ak dev --no-open`，输出与文档一致。

## Workflow follow-up

- 评审通过后归档该 change（`openspec archive add-dev-webui --yes`），并用 `openspec validate --specs` 确认正式规范无损合入。
