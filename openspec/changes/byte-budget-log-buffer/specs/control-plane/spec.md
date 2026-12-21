## ADDED Requirements

### Requirement: 程序投影携带日志缓冲上限

程序投影 SHALL 携带只读的 `log_buffer_bytes`（整数，字节）：该程序生效的内存日志
缓冲字节上限（含 `log.buffer_size` 按程序/应用/默认层合并后的值，未必等于 daemon
全局默认）。该字段 SHALL 随 `/v1/status`、`/v1/programs`、`/api/*` 与 WS 快照同源
导出，MUST NOT 只在其中一处出现；对旧消费者 MUST 可安全忽略。

#### Scenario: 程序投影携带生效上限

- **WHEN** 某程序未声明覆盖、daemon `log_buffer_size` 为 2MB，请求 `GET /v1/status`
- **THEN** 该程序投影的 `log_buffer_bytes` 为 2097152

#### Scenario: 程序覆盖反映到投影

- **WHEN** 某程序声明 `log.buffer_size = "1MB"` 并已注册/启动，请求 `GET /v1/programs`
- **THEN** 该程序投影的 `log_buffer_bytes` 为 1048576，其他程序仍为全局默认

#### Scenario: 三处投影一致

- **WHEN** 同一时刻读取 `/v1/status` 的程序投影并收到 `/ws` 快照及 `/api/overview`
- **THEN** 三处 `log_buffer_bytes` 完全相同
