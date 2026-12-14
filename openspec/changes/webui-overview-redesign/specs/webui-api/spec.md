# Spec Delta

## ADDED Requirements

### Requirement: 指标历史查询

控制台 SHALL 提供 `GET /api/metrics/history`，返回守护侧保留的指标历史：每程序的 CPU、内存与 stdout / stderr 逐秒日志行数序列，以及系统 CPU 与内存序列；每个序列按时间升序、逐秒一个采样点，最多覆盖最近 300 秒。该端点 SHALL 与其余 `/api/*` 一样要求有效会话，可选参数 `program` 只取单个程序。序列中缺失的采样点 SHALL 以空值表达，MUST NOT 以 0 填充。

#### Scenario: 历史端点返回序列

- **WHEN** 某程序已运行超过 1 分钟且携带有效会话请求该端点
- **THEN** 返回 200，响应含该程序的 CPU、内存与两个流的逐秒序列，采样点按时间升序

#### Scenario: 缺失点为空值

- **WHEN** 某程序在最近 5 分钟内多次停止与启动
- **THEN** 其序列中未运行的采样点为空值，不出现以 0 填充的点

#### Scenario: 未持会话被拒

- **WHEN** 未持有效会话请求该端点
- **THEN** 返回 401，不返回任何历史数据

#### Scenario: 未知程序

- **WHEN** 以不存在的程序名作为 `program` 参数请求该端点
- **THEN** 返回 404 与错误对象，不返回其他程序的历史

### Requirement: 指标历史推送

控制台 SHALL 在 `/ws` 上推送指标历史：连接建立后 MUST 在全量快照之后下发一次全部程序与系统的指标历史；其后 MUST 按守护侧采样节奏推送最新采样点帧（每程序与系统各一个点）。重连后 MUST 重新下发历史。程序重启后，该程序的日志逐秒序列 MUST 重置，CPU 与内存序列 MUST 保留重启前的点并以空值标记断点。指标历史 MUST NOT 进入控制面 `/v1` 投影，`/v1`、CLI 与基准工具的既有契约保持不变。

#### Scenario: 连接后收到历史

- **WHEN** 客户端建立 WebSocket 连接
- **THEN** 首条消息为全量快照，其后收到一次覆盖全部程序与系统的指标历史帧

#### Scenario: 按采样节奏推送

- **WHEN** 守护进程完成一次新的采样且连接保持
- **THEN** 客户端在一个采样周期内收到含全部程序与系统最新采样点的帧

#### Scenario: 重连重发历史

- **WHEN** 连接断开后客户端重连
- **THEN** 再次收到快照与完整的指标历史，不依赖跨连接续传

#### Scenario: 重启后日志序列重置

- **WHEN** 某程序被重启
- **THEN** 该程序的 stdout / stderr 逐秒序列从重启时刻重新累计，重启前的日志行数不带入

#### Scenario: 控制面投影不变

- **WHEN** 同一时刻读取 `GET /v1/status` 与控制台的历史通道
- **THEN** `/v1/status` 的字段与形状不因历史能力而变化，CLI 与基准工具的读取结果不受影响

## MODIFIED Requirements

### Requirement: 控制台的 dev 宿主

`ak dev` SHALL 能与守护宿主共用同一个内嵌控制台实现（同一 SPA、`/api` 路由、投影、WS 帧、鉴权与动作执行器），只在宿主差异处收敛：

- 读：`/api/overview`、`/api/programs`、`/api/programs/{name}`、`/api/metrics/history`（返回 200 与空序列）、`/ws`；
- 程序控制：`POST /api/programs/{name}/start|stop|restart`；
- 自定义动作：`POST /api/programs/{name}/actions/{action}`；
- 鉴权：`/api/health`、`/api/mode` 免凭据，其余 `/api/*` 与 `/ws` 要求会话。

程序控制响应 SHALL 与守护宿主的 `{"result": ...}` 形状一致；自定义动作响应 SHALL 与守护宿主同一 `ActionResult` 形状。状态码语义 SHALL 与守护宿主一致：未知程序或动作 404、`start` 冲突与动作互斥 409、`stop` 已停止幂等成功、动作超时/执行失败按既有映射。

dev 宿主 MUST NOT 提供移除应用/程序、`/api/apply` 与 `/api/pending`：这些请求 SHALL 返回 403 与明确的「dev 宿主不支持」错误，MUST NOT 改变任何程序状态或写注册表。`/api/programs/{name}/logs` SHALL 返回 404：dev 不采集程序输出。

`/api/mode` SHALL 在两个宿主都可用，按宿主返回 `{"mode":"dev"}` / `{"mode":"daemon"}`。dev 宿主的 `/api/overview` SHALL 使用既有投影字段形状（含 `actions` 列表），`daemon` 段以 dev 实例填充：`socket` 不暴露控制面端点、`config_source` 为声明文件路径、`apps` 为本次声明数、`managed_by` 为空、指标字段为空/零且不得伪造。dev 宿主没有指标采样器：MUST NOT 推送指标历史帧与采样点帧，MUST NOT 伪造指标历史。

#### Scenario: 运行模式标注

- **WHEN** 浏览器分别访问 dev 实例与守护实例的 `/api/mode`（均不带会话）
- **THEN** 前者返回 `{"mode":"dev"}`，后者返回 `{"mode":"daemon"}`，两者均返回 200

#### Scenario: 读端点反映 dev 状态

- **WHEN** dev 实例中程序 `web` 正在运行，携带会话 cookie 请求 `/api/overview`
- **THEN** 返回 200，`programs` 中 `web` 的 `state` / `pid` / `restart_backoff` / `command` / `work_dir` / `actions` 与终端状态一致

#### Scenario: 程序控制端点

- **WHEN** 携带有效会话依次对 dev 实例 `POST /api/programs/web/stop` 与 `/api/programs/web/start`
- **THEN** 两次均返回 200 与 `{"result": ...}`，`/api/overview` 反映 stopped 与重新 running（新 pid）

#### Scenario: 自定义动作端点

- **WHEN** 声明动作 `build`，携带有效会话 `POST /api/programs/web/actions/build`
- **THEN** 返回 200 与 `ActionResult`（含 exit_code、duration_ms、output 尾部），与守护宿主同一字段形状

#### Scenario: 不支持的操作被拒绝

- **WHEN** 对 dev 实例请求 `/api/apps/web/remove`、`/api/apply`、`/api/pending` 或 `/api/programs/web/logs`
- **THEN** 前三者返回 403、日志端点返回 404，程序与运行状态不变

#### Scenario: WS 首帧为快照

- **WHEN** 携带有效会话连接 dev 实例的 `/ws`
- **THEN** 首帧为全量快照；程序状态变化（含控制与动作引起的重启）时推送新的状态，与守护宿主的帧语义一致；dev 宿主 MUST NOT 推送日志帧（无日志源）

#### Scenario: token 随运行轮换

- **WHEN** 使用上一次 `ak dev` 打印的 token 访问新 dev 实例
- **THEN** 换票返回 401，不建立会话（每次运行的 token 独立）

#### Scenario: 指标历史为空

- **WHEN** 携带有效会话请求 dev 实例的 `GET /api/metrics/history` 并连接其 `/ws`
- **THEN** 端点返回 200 与空序列（不伪造采样点），WS 首帧之后不推送指标历史帧与采样点帧

