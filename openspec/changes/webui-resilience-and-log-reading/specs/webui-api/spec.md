## ADDED Requirements

### Requirement: 守护概况携带日志缓冲上限

`/v1/status`、`/api/overview` 与 `/ws` 快照中的守护进程概况 SHALL 携带只读的
`log_buffer_lines`：守护配置 `daemon.log_buffer_lines` 的生效值（正整数，缺省 1000），
供控制台标明日志 tail 的实际上限。三处投影 MUST 取自同一结构体、同源同构；该字段对
旧消费者 MUST 可安全忽略。

#### Scenario: 控制面投影含缓冲上限

- **WHEN** 请求 `GET /v1/status`
- **THEN** `daemon.log_buffer_lines` 为守护配置的生效值（未配置时为 1000）

#### Scenario: 控制台投影与 WS 同构

- **WHEN** 同一时刻读取 `GET /api/overview` 与收到 `/ws` 快照帧
- **THEN** 两者的 `daemon.log_buffer_lines` 与 `/v1/status` 完全一致
