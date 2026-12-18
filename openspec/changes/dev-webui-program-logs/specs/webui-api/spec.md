# Spec Delta

## MODIFIED Requirements

### Requirement: 控制台的 dev 宿主

`ak dev` SHALL 能与守护宿主共用同一个内嵌控制台实现（同一 SPA、`/api` 路由、
投影、WS 帧、鉴权与动作执行器），只在宿主差异处收敛：

- 读：`/api/overview`、`/api/programs`、`/api/programs/{name}`、
  `/api/programs/{name}/logs`、`/ws`；
- 程序控制：`POST /api/programs/{name}/start|stop|restart`；
- 自定义动作：`POST /api/programs/{name}/actions/{action}`；
- 鉴权：`/api/health`、`/api/mode` 免凭据，其余 `/api/*` 与 `/ws` 要求会话；
- 日志：`GET /api/programs/{name}/logs?stream=out|err&tail=N` SHALL 返回与守护宿主
  同形状的 `{"program": <名>, "lines": [...]}`（未知程序 404、非法 `stream` 400、
  `tail` 缺省取既有默认值）；日志 SHALL 来自本次 dev 运行的进程内 pump 内存环形
  缓冲，MUST NOT 读取日志文件；`/ws` 的日志订阅 SHALL 与守护宿主同一语义（先补发
  环形缓冲的 tail 再 follow，批量帧与「跳过 N 行」标记不变）。

程序控制响应 SHALL 与守护宿主的 `{"result": ...}` 形状一致；自定义动作响应 SHALL
与守护宿主同一 `ActionResult` 形状。状态码语义 SHALL 与守护宿主一致：未知程序或
动作 404、`start` 冲突与动作互斥 409、`stop` 已停止幂等成功、动作超时/执行失败
按既有映射。

dev 宿主 MUST NOT 提供移除应用/程序、`/api/apply` 与 `/api/pending`：这些请求
SHALL 返回 403 与明确的「dev 宿主不支持」错误，MUST NOT 改变任何程序状态或写
注册表。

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

#### Scenario: dev 日志端点返回内存 tail

- **WHEN** 默认 `ak dev` 中程序 `web` 已输出多行，携带会话 cookie 请求
  `GET /api/programs/web/logs?stream=out&tail=5`
- **THEN** 返回 200 与 `{"program":"web","lines":[...]}`（最近 5 行），字段形状与
  守护宿主一致，且不要求任何日志文件存在

#### Scenario: dev 日志订阅先补发后跟随

- **WHEN** 携带有效会话连接 dev 实例 `/ws` 并订阅 `web` 的 out 流
- **THEN** 先收到环形缓冲的 tail，随后程序新输出的行以日志帧推送；批量帧与
  「跳过 N 行」标记的语义与守护宿主一致

#### Scenario: dev 日志端点仍要求会话

- **WHEN** 不带会话请求 dev 实例 `/api/programs/web/logs`
- **THEN** 返回 401，不返回日志内容

#### Scenario: dev 日志端点错误语义与守护一致

- **WHEN** 携带有效会话请求未知程序的日志，或 `stream` 不是 `out` / `err`
- **THEN** 前者 404、后者 400

#### Scenario: 不支持的操作被拒绝

- **WHEN** 对 dev 实例请求 `/api/apps/web/remove`、`/api/apply` 或
  `/api/pending` 及程序移除
- **THEN** 返回 403 与「dev 宿主不支持」，程序与运行状态不变

#### Scenario: WS 首帧为快照

- **WHEN** 携带有效会话连接 dev 实例的 `/ws`
- **THEN** 首帧为全量快照；程序状态变化（含控制与动作引起的重启）时推送新的状态，
  日志订阅的日志帧按上述语义推送，与守护宿主的帧语义一致

#### Scenario: token 随运行轮换

- **WHEN** 使用上一次 `ak dev` 打印的 token 访问新 dev 实例
- **THEN** 换票返回 401，不建立会话（每次运行的 token 独立）
