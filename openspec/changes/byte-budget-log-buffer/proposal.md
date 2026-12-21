# Proposal

## Why

日志环形缓冲现在按**行数**计（`daemon.log_buffer_lines` 默认 1000 行），内存占用并不受控：
一行可能几十 KB，程序/流一多总占用会远超预期；同时 dev 只沿用守护默认值、不能按程序
调整。用户需要「每个程序默认 2MB 的内存日志预算」，超出按字节截断、可全局配置并按
程序覆盖（dev 也生效）。daemon 与 dev 共用同一环形缓冲实现与日志端点，字节预算应
一次改在共享层。

## What Changes

- **BREAKING 按字节预算**：每个程序的内存日志缓冲改为 `stdout + stderr` **合计**的
  字节预算，默认 **2MB（2×1024² 字节）**；不再按行数限制。预算按日志文本 UTF-8
  字节计数，程序重启累积、进程结束清空。
- **截断语义**：写入新行时按到达顺序从**最旧整行**开始淘汰（out/err 一起参与排序），
  保留最新内容；单行本身超过预算时截断为预算内的行首前缀（UTF-8 字符边界），内存
  缓冲、`tail` 与实时 follow 看到同一截断结果；落盘文件与终端仍得到完整原文。
- **配置**：全局 `[daemon] log_buffer_size = "2MB"`（尺寸字符串，沿用现有 size 解析，
  `ak config --set/get`、init 模板、校验均支持，必须 > 0）；按程序覆盖
  `[program.<名>.log] buffer_size = "2MB"`，沿用 `log` 表的 `program > [app] >
  [app-default]` 逐字段合并，其下以 `daemon.log_buffer_size` 作为全局默认。dev 也
  读取并按声明生效 `buffer_size`（仍忽略 `max_size`/`keep` 轮转），默认 2MB。
- **BREAKING 删除旧键**：`daemon.log_buffer_lines` 移除；配置/校验/`ak config
  --set/get/delete`/init 模板遇到它时明确报错并提示改用 `log_buffer_size`，不再保留
  按行上限。
- **投影与 UI**：`daemon.log_buffer_lines` 删除，改为 `daemon.log_buffer_bytes`
  （全局默认的字节数）；程序投影新增生效的 `log_buffer_bytes`（含覆盖）；`/v1/status`、
  `/v1/programs`、`/api/overview`、WS 快照同源。日志工具栏显示当前行数与该程序的
  生效字节上限（如「12 行 · 缓冲上限 2.0 MB」），不再拿行数与字节比较；查看器自身
  5000 行本地上限不变。
- **不变的部分**：daemon 的日志文件落盘/轮转（`log.max_size`/`keep`）、`ak log`
  的 tail/follow 与 Gap/批量帧语义、daemon 自身进程日志、dev 采集开关与零落盘契约、
  `--no-webui` 单程序直通 TTY 均不变。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `log-management`: 「环形缓冲与日志查询」改为按程序共享字节预算；新增超限淘汰与
  超长行截断（含 tail/follow 一致、磁盘/终端原文不变）。
- `configuration`: `log` 表新增 `buffer_size`；新增 `log_buffer_size` 全局默认与
  合并/校验；删除 `log_buffer_lines`（配置、`config --set/get`、init 模板、示例）。
- `control-plane`: 程序投影新增生效的 `log_buffer_bytes`（随 `/v1/status`、
  `/v1/programs`、`/api/*` 与 WS 快照同源）。
- `webui-api`: 守护概况的日志缓冲上限由 `log_buffer_lines` 改为 `log_buffer_bytes`
  （全局默认字节数）；与程序级生效上限同源。
- `webui-ui`: 日志工具栏的行数/上限标注改为「保留行数 + 程序生效字节上限」。
- `foreground-run`: dev 内存日志缓冲改为每程序 out/err 合计字节预算、默认 2MB，
  支持声明里的 `log.buffer_size` 覆盖；`log` 表仍只忽略轮转字段。

## Impact

- 代码：
  - `src/pump.rs`：Ring/缓冲改为共享字节预算（跨流淘汰、超长行截断、订阅者与速率
    保持现有语义）；无文件 sink 路径不变。
  - `src/program.rs`、`src/supervisor.rs`：程序创建时按生效字节预算构造缓冲；投影
    /重启/清空语义。
  - `src/config.rs`：daemon 配置新键/旧键拒绝、`LogOptions.buffer_size` 解析与逐层
    合并、`config` 子命令白名单与模板。
  - `src/server.rs`：`DaemonInfo.log_buffer_bytes`、`ProgramInfo.log_buffer_bytes`
    及三处投影同源。
  - `webui/src`：类型、日志查看器的上限标注/取值（改用程序投影）、相关夹具与测试。
  - `README.md`：开发模式与配置说明更新。
- 测试：Rust 单测（配置解析/合并/旧键拒绝、环形缓冲字节预算/跨流淘汰/超长行截断、
  tail/follow/订阅者、投影同源、dev 覆盖）；`tests/foreground_dev.rs` dev 覆盖；
  `webui` 组件/类型测试；`xtask` e2e 投影与 dev 日志断言；firehose bench 回归。
- 依赖：不新增。
- 协议/API：`/v1`、`/api`、WS 投影删除 `log_buffer_lines`、新增 `log_buffer_bytes`
  （daemon 与每程序）；属于对旧消费者的破坏性字段变更。`tail=N` 仍按行。
