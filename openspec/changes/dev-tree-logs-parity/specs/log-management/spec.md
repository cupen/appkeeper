# log-management Delta: dev-tree-logs-parity

## MODIFIED Requirements

### Requirement: 输出捕获

appkeeper SHALL 捕获每个子进程的 stdout 与 stderr，并统一进入日志泵（内存环形缓冲加可选落盘）。是否落盘 SHALL 由 `log` 表的 `file` 开关控制（缺省：守护形态 `true`，`ak dev` 形态 `false`）：开启时分别追加写入 `{log_dir}/{name}.out.log` 与 `{log_dir}/{name}.err.log`；`ak dev` 的日志目录为声明文件所在目录下的 `.appkeeper/logs/`（即 `{声明目录}/.appkeeper/logs/{name}.out.log` 与 `.err.log`）；关闭时不创建、不写入任何日志文件，仅保留内存环形缓冲与终端输出。程序重启 SHALL 继续追加到同一组文件而不是覆盖。子进程的 stdin：守护形态与 `ak dev` 多程序形态连接到空输入；`ak dev` 单程序形态继承调用方终端输入（终端形态经 pty 转发）。

#### Scenario: 标准输出落盘

- **WHEN** 受管程序向 stdout 写入文本且 `log.file` 生效为 `true`
- **THEN** 该文本出现在该程序的 out.log 中

#### Scenario: 重启后追加不覆盖

- **WHEN** 程序崩溃并被自动重启后再次输出，且 `log.file` 生效为 `true`
- **THEN** 新输出追加在同一日志文件末尾，先前内容保留

#### Scenario: 关闭落盘只保留内存与终端

- **WHEN** 程序声明 `log = { file = false }` 并向 stdout/stderr 写入文本
- **THEN** 不创建任何日志文件、不写盘，输出仍出现在终端与该程序的内存环形缓冲（控制台日志查询可读）

#### Scenario: dev 开启落盘写到声明目录

- **WHEN** `ak dev` 运行声明含 `log = { file = true }` 的单程序并产生输出
- **THEN** 输出写入 `{声明目录}/.appkeeper/logs/{name}.out.log` / `.err.log`，不触碰 daemon 的 `log_dir`

### Requirement: 按大小轮转

每个日志文件 SHALL 默认启用按大小轮转：阈值缺省 `50MB`、保留份数缺省 `2`（每流盘上最多 3 个文件：当前 + 2 份轮转归档），out 与 err 两个流 SHALL 各自独立轮转、互不影响。轮转仅在 `log.file` 生效为 `true` 时发生（`file = false` 时没有日志文件，也不发生轮转）；`ak dev` 开启落盘时在其声明目录日志目录下沿用同一策略、命名与缺省值。程序 SHALL 通过 `log` 表配置：`log = { max_size = "…", keep = N }`（等价 section 写法 `[program.<name>.log]`），`log.max_size = "0"` 显式禁用轮转。超过阈值时当前文件 SHALL 被移出写入路径并立即新开当前文件继续追加；轮转归档 SHALL 以 gzip 压缩写成 `.1.gz`、`.2.gz`…，更早的归档依次顺延，超出保留份数的最旧归档被删除。压缩 MUST 在 pump 线程之外执行，MUST NOT 使管道排空产生无界阻塞窗口；压缩失败 SHALL 降级保留未压缩归档（`.1`）并告警，MUST NOT 丢失已写入内容。`keep = 0` 表示轮转时直接删除当前文件、不保留归档。轮转 SHALL 发生在写入路径上，不丢失已写入的行；升级前遗留的未压缩归档（`.1`、`.2`…）SHALL 在后续轮转顺延时被删除，不长期残留。

#### Scenario: 缺省配置下默认轮转

- **WHEN** 程序未声明 `log` 表，某流当前日志文件大小超过 50MB 后程序继续输出
- **THEN** 当前文件被移出并压缩为 `.1.gz`，新输出从新的当前文件继续，无需任何配置

#### Scenario: 超过阈值触发轮转

- **WHEN** 程序声明 `log = { max_size = "10MB" }`，该流日志超过阈值后继续输出
- **THEN** 旧内容被压缩为 `.1.gz`，当前文件从新内容继续

#### Scenario: 保留份数受限

- **WHEN** 轮转归档数量超过 `log.keep`
- **THEN** 最旧的归档被删除，盘上最多保留 `keep` 份归档

#### Scenario: 两流独立轮转

- **WHEN** 程序的 err 流已轮转多次而 out 流从未超过阈值
- **THEN** 仅 err 流发生轮转，out 流保持单一文件继续追加

#### Scenario: 显式禁用轮转

- **WHEN** 程序声明 `log = { max_size = "0" }` 且日志持续增长
- **THEN** 任何流都不发生轮转与压缩，日志持续追加到同一文件

#### Scenario: 轮转归档自动压缩

- **WHEN** 任一流触发一次轮转
- **THEN** 盘上出现 `.1.gz` 且不存在同名的 `.1`，归档内容可用 gzip 解压还原

#### Scenario: 压缩失败降级

- **WHEN** 压缩归档时磁盘满或临时目录不可写
- **THEN** 归档以未压缩的 `.1` 保留并记录告警，已写入内容不丢失，pump 继续排空

#### Scenario: 压缩不阻塞排空

- **WHEN** 程序以高速率持续输出且恰逢一次大文件轮转
- **THEN** 子进程写入不因压缩而阻塞，管道排空持续进行

#### Scenario: keep 为零时轮转即删除

- **WHEN** 程序声明 `log = { keep = 0 }` 且某流触发轮转
- **THEN** 当前文件被删除并新开空文件，不产生任何归档

#### Scenario: dev 开启落盘时同样轮转

- **WHEN** `ak dev` 的单程序声明 `log = { file = true, max_size = "1KB", keep = 1 }` 并持续输出超过阈值
- **THEN** `{声明目录}/.appkeeper/logs/` 下当前文件被轮转为 `.1.gz`，新输出写入新的当前文件，最多保留 1 份归档

#### Scenario: 关闭落盘时轮转参数无效果

- **WHEN** 程序声明 `log = { file = false, max_size = "1KB" }` 并持续输出
- **THEN** 不创建日志文件、不产生归档，配置仍通过校验
