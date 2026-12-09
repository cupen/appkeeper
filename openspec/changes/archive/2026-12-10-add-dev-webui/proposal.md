# Proposal

## Why

`ak dev` 目前是第二套编排引擎。`ManagedProgram`（7 态状态机、退避、重启策略、
健康、pump、沙箱）已经由守护与 dev 共用，`SpawnMode` 也早已把「前台/后台」收敛成
附着形态（`Daemon` 管道+落盘+独立进程组 / `DevDirect` 继承终端 stdio /
`DevPrefixed` 管道+逐行前缀且不落盘）。但 `src/foreground.rs` 仍自己实现了排序
启动、依赖等待、健康调度、逆序停止、信号与退出码——与 `Supervisor` 平行的一份。

一旦要给 dev 加控制台与动作，这份平行实现就会变成三份：dev 的命令队列、dev 的
状态快照/推送、dev 的动作执行。语义迟早漂移，而用户看到的正是漂移：同一个
`start` 在两个宿主上行为不同、同一个动作结果形状不同。

真正属于「守护」的只有四件事：注册表扫描、`state.json` 持久化、控制面 socket、
永续循环。它们都是**宿主策略**，不是编排逻辑。`Supervisor` 完全可以以
`Host::Dev` 运行在 `ak dev` 进程内：同一状态机、同一命令队列、同一健康探测、
同一动作执行器、同一控制台路由。dev 需要的只是「不落盘、不扫注册表、全部程序都
启动、依赖就绪含健康确认、全部终态即退出」这几条策略，以及一个只监听回环的临时
端口。

开发循环里的高频操作也由此闭环：改完代码跑一个 `build` 动作，再点控制台的重启
按钮——`Command::Restart` 与 `execute_custom_action` 都是现成的同一条路径。

## What Changes

- **单一编排引擎**：`Supervisor` 增加宿主（`Host::{Daemon, Dev}`）与一组具名策略
  轴（拉起门槛、依赖就绪、持久化、注册表监视、生命周期、停机顺序、轮询间隔）。
  守护路径保持 `Host::Daemon` 默认值，行为零变化。
- **dev 以进程内 Supervisor 运行**：`Supervisor::new` 的目录创建、状态迁移与
  `state.json` 读写只在 `Persistence::Disk` 下发生；dev 走 `Persistence::Memory`，
  不建目录、不写盘。dev 用 `bootstrap_resolved(ResolvedApp)` 直接装载已渲染的
  声明，不扫描 `app_dir`、不产生注册记录。
- **`src/foreground.rs` 收缩为 dev 宿主接线**：声明发现与渲染（留在入口）、
  提权拒绝、信号安装、终端生命周期行的渲染线程、退出码映射。删除自有的 tick /
  排序 / 依赖 / 健康 / 停止循环。
- **控制台完全复用**：dev 启动 `web::serve` + `build_router`，同一 SPA、投影、
  WS 帧、鉴权、程序控制与自定义动作端点；差异收敛为三处——`/api/mode` 标注宿主、
  一层能力门（注册表端点 403、日志端点 404）、dev 的投影取值（不暴露控制面端点、
  指标为空）。
- **默认开启 + 两个旗标**：只绑 `127.0.0.1` 的临时端口，每次运行随机 token，终端
  打印带 `?token=` 的 URL 并自动打开浏览器；`--no-webui` 完全关闭，`--no-open`
  只伺服不打开。
- **保持 dev 既有契约**：不联系/不拉起守护进程、不监听控制面 socket、不注册、
  `ak dev` 自身零落盘、单程序 stdio 直通、`restart = "no"` 仍首次启动、依赖就绪
  含健康确认、按启动逆序停止、退出码规则不变。
- **两处语义向守护对齐**（有意为之）：控制台 `stop` 对已停止程序幂等成功；
  显式 `start` 不因依赖未就绪而额外拒绝。动作输出在 dev 宿主写入进程日志
  （`ak dev -v` 可见），响应尾部在控制台呈现。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `foreground-run`: `ak dev` 改为复用守护编排引擎（宿主策略）、新增内嵌控制台与
  `--no-webui` / `--no-open`；「无守护运行边界」允许仅回环、带 token、可控制本次
  dev 实例的本地控制台。
- `webui-api`: 控制台在两个宿主上共用同一实现，dev 宿主按能力收敛端点并标注
  `/api/mode`。
- `webui-ui`: 前端按运行模式收敛入口（dev 保留控制与动作，隐藏注册表操作与日志
  查看）。
- `actions`: 动作执行契约覆盖两个宿主——同一执行路径，dev 无控制面（动作不得
  依赖 `ak` 控制命令），`${daemon.*}` 的 dev 取值。

## Impact

- 代码：
  - `src/supervisor.rs`：`Host` + 策略轴、`new_for(host, …)`、内存 bootstrap、
    `run` 返回 `RunOutcome`、健康检查器线程下沉为共享 helper、
    `action_context()` 方法（取代自由函数 `run_context`）。
  - `src/foreground.rs`：收缩为宿主接线 + 终端渲染线程 + 退出码映射。
  - `src/web.rs`：`/api/mode`、能力门中间件、`serve` 回报实际监听地址。
  - `src/server.rs`：投影与动作上下文按宿主取值（`daemon_info` /
    `program_config_path` / `execute_custom_action`）。
  - `src/main.rs`：`Dev` 旗标、控制台生命周期、dev 启动序列。
  - `src/webui_open.rs`：抽出 `open_url`。
  - `webui/src`：模式类型与入口收敛。
- 测试：守护回归门禁（`cargo test --workspace` + `xtask e2e`，先于任何改动）、
  策略轴表驱动单测、dev 零落盘不变量测试、dev/守护投影形状一致性测试、dev 控制台
  e2e（换票 → 读 → 控制 → 动作 → 403/404 → WS）、前端模式测试。
- 文档：`README.md` 开发模式一节。
- 不新增依赖；控制面 `/v1`、注册表、守护默认行为与日志契约不变。

## Risk Note

改动落在守护核心。缓解顺序写进 tasks：先用既有测试把守护行为钉成基线，再引入
`Host`（daemon 分支逐项保持原表达式），dev 接线放在最后，且 dev 侧不新增任何
编排/动作实现。
