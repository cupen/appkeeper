## MODIFIED Requirements

### Requirement: 守护概况携带日志缓冲上限

`/v1/status`、`/api/overview` 与 `/ws` 快照中的守护进程概况 SHALL 携带只读的
`log_buffer_bytes`：守护配置 `daemon.log_buffer_size` 的生效字节数（正整数，缺省
2×1024² 字节），供控制台标明全局默认的日志缓冲上限；旧字段 `log_buffer_lines`
SHALL NOT 再出现在投影中。三处投影 MUST 取自同一结构体、同源同构；该字段对
旧消费者 MUST 可安全忽略。每程序生效的字节上限由程序投影的 `log_buffer_bytes`
携带（见 control-plane）；控制台日志面板 SHALL 使用程序投影值。

#### Scenario: 控制面投影含缓冲上限

- **WHEN** 请求 `GET /v1/status`
- **THEN** `daemon.log_buffer_bytes` 为守护配置的生效字节数（未配置时为 2097152），
  且不含 `daemon.log_buffer_lines`

#### Scenario: 控制台投影与 WS 同构

- **WHEN** 同一时刻读取 `GET /api/overview` 与收到 `/ws` 快照帧
- **THEN** 两者的 `daemon.log_buffer_bytes` 与 `/v1/status` 完全一致

#### Scenario: 程序覆盖在控制台投影可见

- **WHEN** dev 或 daemon 中某程序用 `log.buffer_size = "1MB"` 覆盖，读取 `/api/overview`
- **THEN** 该程序投影的 `log_buffer_bytes` 为 1048576，而 `daemon.log_buffer_bytes`
  仍为全局默认
