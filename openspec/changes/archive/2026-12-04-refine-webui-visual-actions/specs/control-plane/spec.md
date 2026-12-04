## ADDED Requirements

### Requirement: 程序投影的动作清单与退出信息

程序投影 SHALL 携带该程序声明的自定义动作清单 `actions`：每项含 `name`、`command`（声明中的命令模板原文，未做变量替换）与 `timeout`（秒），按名称排序；未声明动作时为空数组。程序投影 SHALL 另含四个可空的字段，描述最近一次结束的运行尝试：子进程以退出码结束时 `last_exit_code` 为该码、`last_exit_signal` 为 `null`；被信号终止时前者为 `null`、后者为信号编号；这两种情况下 `last_exit_duration_secs` 为该次运行的时长（秒），`last_exit_error` 为 `null`。运行尝试未能产生子进程（沙箱准备失败或 spawn 失败）时，`last_exit_code`、`last_exit_signal` 与 `last_exit_duration_secs` 均为 `null`，`last_exit_error` 为守护写下的失败原因。尚未有任何运行尝试结束时四个字段均为 `null`。既有 `last_exit` 字段保留且语义不变。以上字段为增量扩展，随程序投影同源导出到 `/v1/status`、`/v1/programs`、`/api/*` 与 WS 帧，不得只在其中一处出现；仅动作清单发生变化时，WS 增量 SHALL 推送该程序。

#### Scenario: 投影携带动作清单

- **WHEN** 程序声明了 `[program.web.action.rebuild]`（`timeout = 120`），请求 `GET /v1/status`
- **THEN** 该程序的 `actions` 含 `{ name: "rebuild", command: <命令原文>, timeout: 120 }`

#### Scenario: 退出信息结构化

- **WHEN** 程序的子进程运行 4.5 秒后以退出码 3 结束
- **THEN** `last_exit_code` 为 3、`last_exit_signal` 与 `last_exit_error` 为 null、`last_exit_duration_secs` 约为 4.5；随后一次运行被 SIGKILL 终止后 `last_exit_code` 为 null、`last_exit_signal` 为 9

#### Scenario: 未能启动的退出信息

- **WHEN** 最近一次运行尝试因沙箱准备失败或 spawn 失败而没有产生子进程
- **THEN** `last_exit_code`、`last_exit_signal` 与 `last_exit_duration_secs` 为 null，`last_exit_error` 为守护写下的失败原因；此后的一次正常退出把 `last_exit_error` 置回 null

#### Scenario: 动作变更随增量推送

- **WHEN** 一次已生效的配置变更只为某程序新增了一个动作
- **THEN** WS 增量帧推送该程序，其 `actions` 含新动作

#### Scenario: 未声明动作与尚未退出

- **WHEN** 程序没有声明任何动作，且启动后尚未有运行尝试结束
- **THEN** 其 `actions` 为空数组，四个退出字段均为 null
