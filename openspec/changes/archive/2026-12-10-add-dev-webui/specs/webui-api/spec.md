# Spec Delta

## MODIFIED Requirements

### Requirement: 与守护进程同进程共存

控制台有两种宿主。守护宿主下，控制台服务器 MUST 与守护循环运行在同一进程并共享
同一 `Supervisor`：状态读取 SHALL 来自共享状态（与控制面相同的锁），控制命令
SHALL 经命令队列在守护循环中执行，日志 SHALL 来自 pump 环形缓冲。dev 宿主下，
控制台 MUST 与 `ak dev` 运行在同一进程并共享其进程内 `Supervisor`：状态读取、
控制命令、自定义动作与推送 SHALL 复用守护宿主的同一实现，仅按宿主关闭注册表与
日志端点（见「控制台的 dev 宿主」）。控制台服务器 SHALL 随其宿主结束而退出
（守护宿主：Ctrl+C 或 `POST /v1/shutdown`；dev 宿主：`ak dev` 结束）。`ak daemon`
子命令族 SHALL 是唯一的守护入口（运行入口为 `ak daemon start`）；守护宿主的
控制台是否伺服 SHALL 由 daemon 配置决定（见「配置驱动的控制台生命周期」），
MUST NOT 存在独立的启动模式子命令。

#### Scenario: webui 反映真实状态

- **WHEN** 控制台伺服中且某程序进入 fatal
- **THEN** `GET /api/programs/{name}` 与 WebSocket 推送均反映 fatal

#### Scenario: 随守护进程退出

- **WHEN** 发送 `POST /v1/shutdown` 或 Ctrl+C
- **THEN** 控制台服务器随之退出，进程正常终止

## ADDED Requirements

### Requirement: 控制台的 dev 宿主

`ak dev` SHALL 能与守护宿主共用同一个内嵌控制台实现（同一 SPA、`/api` 路由、
投影、WS 帧、鉴权与动作执行器），只在宿主差异处收敛：

- 读：`/api/overview`、`/api/programs`、`/api/programs/{name}`、`/ws`；
- 程序控制：`POST /api/programs/{name}/start|stop|restart`；
- 自定义动作：`POST /api/programs/{name}/actions/{action}`；
- 鉴权：`/api/health`、`/api/mode` 免凭据，其余 `/api/*` 与 `/ws` 要求会话。

程序控制响应 SHALL 与守护宿主的 `{"result": ...}` 形状一致；自定义动作响应 SHALL
与守护宿主同一 `ActionResult` 形状。状态码语义 SHALL 与守护宿主一致：未知程序或
动作 404、`start` 冲突与动作互斥 409、`stop` 已停止幂等成功、动作超时/执行失败
按既有映射。

dev 宿主 MUST NOT 提供移除应用/程序、`/api/apply` 与 `/api/pending`：这些请求
SHALL 返回 403 与明确的「dev 宿主不支持」错误，MUST NOT 改变任何程序状态或写
注册表。`/api/programs/{name}/logs` SHALL 返回 404：dev 不采集程序输出。

`/api/mode` SHALL 在两个宿主都可用，按宿主返回 `{"mode":"dev"}` /
`{"mode":"daemon"}`。dev 宿主的 `/api/overview` SHALL 使用既有投影字段形状
（含 `actions` 列表），`daemon` 段以 dev 实例填充：`socket` 不暴露控制面端点、
`config_source` 为声明文件路径、`apps` 为本次声明数、`managed_by` 为空、指标
字段为空/零且不得伪造。

#### Scenario: 运行模式标注

- **WHEN** 浏览器分别访问 dev 实例与守护实例的 `/api/mode`（均不带会话）
- **THEN** 前者返回 `{"mode":"dev"}`，后者返回 `{"mode":"daemon"}`，两者均返回 200

#### Scenario: 读端点反映 dev 状态

- **WHEN** dev 实例中程序 `web` 正在运行，携带会话 cookie 请求 `/api/overview`
- **THEN** 返回 200，`programs` 中 `web` 的 `state` / `pid` / `restart_backoff` /
  `command` / `work_dir` / `actions` 与终端状态一致

#### Scenario: 程序控制端点

- **WHEN** 携带有效会话依次对 dev 实例 `POST /api/programs/web/stop` 与
  `/api/programs/web/start`
- **THEN** 两次均返回 200 与 `{"result": ...}`，`/api/overview` 反映 stopped 与
  重新 running（新 pid）

#### Scenario: 自定义动作端点

- **WHEN** 声明动作 `build`，携带有效会话 `POST /api/programs/web/actions/build`
- **THEN** 返回 200 与 `ActionResult`（含 exit_code、duration_ms、output 尾部），
  与守护宿主同一字段形状

#### Scenario: 不支持的操作被拒绝

- **WHEN** 对 dev 实例请求 `/api/apps/web/remove`、`/api/apply`、`/api/pending`
  或 `/api/programs/web/logs`
- **THEN** 前三者返回 403、日志端点返回 404，程序与运行状态不变

#### Scenario: WS 首帧为快照

- **WHEN** 携带有效会话连接 dev 实例的 `/ws`
- **THEN** 首帧为全量快照；程序状态变化（含控制与动作引起的重启）时推送新的状态，
  与守护宿主的帧语义一致；dev 宿主 MUST NOT 推送日志帧（无日志源）

#### Scenario: token 随运行轮换

- **WHEN** 使用上一次 `ak dev` 打印的 token 访问新 dev 实例
- **THEN** 换票返回 401，不建立会话（每次运行的 token 独立）
