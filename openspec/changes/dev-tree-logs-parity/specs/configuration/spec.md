# configuration Delta: dev-tree-logs-parity

## ADDED Requirements

### Requirement: log 表中的 file 落盘开关

`log` 表 SHALL 新增可选布尔字段 `file`：`true` 落盘并按 `max_size`/`keep` 轮转，
`false` 不写文件不轮转（仅内存环形缓冲与终端）。内联与 section 写法等价；按
`[program.*]` > `[app]` > `[app-default]` > 内置默认逐字段合并；未声明时 daemon
默认 `true`、dev 默认 `false`；非布尔值校验拒绝；`file = false` 与轮转字段并存
被接受且无效果。`file` 不影响内存日志采集与 daemon `log_dir` 约定。

#### Scenario: file 与其他 log 字段逐字段合并

- **WHEN** `[app-default]` 设置 `log = { file = true, keep = 5 }`，某程序只声明 `log = { max_size = "10MB" }`
- **THEN** 该程序的有效策略为 `file = true`、`max_size = "10MB"`、`keep = 5`，未因整表替换丢失其他字段

#### Scenario: 程序显式关闭覆盖 app 默认

- **WHEN** `[app]` 设置 `log = { file = true }`，某程序声明 `log = { file = false }`
- **THEN** 该程序不落盘，同应用其他程序仍按 app 默认落盘

#### Scenario: 非布尔 file 被拒绝

- **WHEN** 程序声明 `log = { file = "false" }` 或 `log = { file = 1 }`
- **THEN** 校验失败并指明 `file` 必须为布尔值，不启动任何进程

#### Scenario: 关闭落盘时轮转字段被接受

- **WHEN** 程序声明 `log = { file = false, max_size = "10MB", keep = 1 }`
- **THEN** 校验通过；运行时该程序不创建日志文件也不轮转
