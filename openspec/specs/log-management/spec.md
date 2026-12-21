# log-management Specification

## Purpose

定义 appkeeper 对子进程输出的接管与日志服务契约：输出捕获与落盘、按大小轮转、内存环形缓冲，以及日志查询/跟随行为和守护进程自身日志。

## Requirements

### Requirement: 输出捕获

appkeeper SHALL 捕获每个子进程的 stdout 与 stderr，并分别追加写入 `{log_dir}/{name}.out.log` 与 `{log_dir}/{name}.err.log`；子进程的 stdin SHALL 连接到空输入。程序重启 SHALL 继续追加到同一组文件而不是覆盖。

#### Scenario: 标准输出落盘

- **WHEN** 受管程序向 stdout 写入文本
- **THEN** 该文本出现在该程序的 out.log 中

#### Scenario: 重启后追加不覆盖

- **WHEN** 程序崩溃并被自动重启后再次输出
- **THEN** 新输出追加在同一日志文件末尾，先前内容保留

### Requirement: 按大小轮转

每个日志文件 SHALL 默认启用按大小轮转：阈值缺省 `50MB`、保留份数缺省 `2`（每流盘上最多 3 个文件：当前 + 2 份轮转归档），out 与 err 两个流 SHALL 各自独立轮转、互不影响。程序 SHALL 通过 `log` 表配置：`log = { max_size = "…", keep = N }`（等价 section 写法 `[program.<name>.log]`），`log.max_size = "0"` 显式禁用轮转。超过阈值时当前文件 SHALL 被移出写入路径并立即新开当前文件继续追加；轮转归档 SHALL 以 gzip 压缩写成 `.1.gz`、`.2.gz`…，更早的归档依次顺延，超出保留份数的最旧归档被删除。压缩 MUST 在 pump 线程之外执行，MUST NOT 使管道排空产生无界阻塞窗口；压缩失败 SHALL 降级保留未压缩归档（`.1`）并告警，MUST NOT 丢失已写入内容。`keep = 0` 表示轮转时直接删除当前文件、不保留归档。轮转 SHALL 发生在写入路径上，不丢失已写入的行；升级前遗留的未压缩归档（`.1`、`.2`…）SHALL 在后续轮转顺延时被删除，不长期残留。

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

### Requirement: 环形缓冲与日志查询

appkeeper SHALL 为每个程序在内存中保留一份有界的最近日志：stdout 与 stderr
共享同一字节预算（默认 2MB = 2×1024² 字节，可由配置覆盖，见 configuration），
按日志文本的 UTF-8 字节计数，不依赖读取磁盘文件；查询 SHALL 支持按流（out/err）
以 `tail=N` 返回最近 N 行，`follow` SHALL 持续推送新增行直到客户端断开或用户
中断。缓冲 SHALL 跨程序重启累积、随程序对象结束清空。

#### Scenario: tail 不受轮转影响

- **WHEN** 日志文件已被轮转多次后查询 `tail=100`
- **THEN** 返回的最近 100 行来自内存缓冲，与磁盘轮转状态无关

#### Scenario: follow 实时推送

- **WHEN** 客户端处于 follow 状态时程序输出新行
- **THEN** 新行在写入磁盘的同时被推送给客户端

#### Scenario: 默认字节预算

- **WHEN** 程序未声明覆盖且 daemon 使用默认配置，out 与 err 合计写入超过 2×1024² 字节
- **THEN** 两流合计保留的日志文本不超过 2×1024² 字节，且保留的是最新内容

#### Scenario: 两流共享预算

- **WHEN** 程序的 stdout 与 stderr 都有输出且合计超过该程序的字节预算
- **THEN** 两流共享同一预算，不会各自获得独立预算

### Requirement: 守护进程自身日志

appkeeper 自身的生命周期事件（启动/关闭、程序启停、退出原因、健康状态变化、reload 结果）SHALL 以带时间戳的行输出到 stderr，级别可通过 `RUST_LOG` 或配置的 `log_level` 调整。后台 detached 模式（`ak daemon start`）下，日志 SHALL 落盘到 `{log_dir}/daemon.out.log` 并按与程序日志相同的默认策略轮转：阈值 `50MB`、保留 `2` 份、归档 gzip（`.1.gz`、`.2.gz`），MUST NOT 引入独立配置键；压缩失败 SHALL 降级保留未压缩归档并告警。前台模式与由 systemd / Windows 服务托管的模式 SHALL 继续写 stderr，不启用文件轮转。

#### Scenario: 程序启停事件可见

- **WHEN** 守护进程启动一个程序或该程序退出
- **THEN** 守护进程日志中出现带时间戳、程序名、pid 与原因的记录

#### Scenario: 后台守护日志按大小轮转

- **WHEN** 后台模式运行且 `daemon.out.log` 超过 50MB
- **THEN** 该文件被轮转为 `daemon.out.log.1.gz`，守护进程继续写入新的 `daemon.out.log`，盘上最多保留 2 份归档

#### Scenario: 前台模式不写日志文件

- **WHEN** 以 `ak daemon start --foreground` 运行
- **THEN** 生命周期日志输出到终端 stderr，不创建或轮转 `daemon.out.log`

### Requirement: 输出排空零反压

appkeeper 对子进程 stdout/stderr 管道的排空 MUST NOT 被下游任何环节反压：
子进程的输出写 MUST NOT 因守护进程自身的处理（落盘、轮转、环形缓冲、
订阅投递、查看者慢消费、指标采集）而阻塞超出操作系统管道固有的缓冲
行为。具体地：

- 泵线程 MUST 持续排空子进程管道；落盘与轮转中发生的文件系统操作
  MUST 有界（批量化、有上限的批量大小），不得引入无上界的阻塞窗口；
- 向订阅者（CLI follow、WS 客户端）的投递 MUST 非阻塞：订阅者消费
  不及时只允许丢弃该订阅者的投递并计数（「跳过 N 行」），MUST NOT
  使泵停止排空或延迟落盘；
- 日志文件写入失败（磁盘满、路径失效等）时，泵 MUST 降级为仅内存
  （环形缓冲）并继续排空管道，MUST NOT 因写盘失败反压子进程；
- 守护进程为日志路径占用的内存在任意输出速率与总输出量下 MUST 有界
  （环形缓冲容量、攒批缓冲、订阅通道均必须有上界）。

#### Scenario: 高速输出不阻塞子进程

- **WHEN** 子进程以 10MB/s 持续写 stdout 且守护进程同时落盘、推送给
  一个正常消费的订阅者
- **THEN** 子进程的输出吞吐不受守护进程影响（无因管道排空不及时导致
  的阻塞），守护进程内存占用保持有界

#### Scenario: 慢订阅者不反压子进程

- **WHEN** 某订阅者停止消费（如浏览器挂起）而子进程持续高速输出
- **THEN** 该订阅者的投递被丢弃并计数，子进程输出与落盘节奏不受任何
  影响

#### Scenario: 磁盘失败降级不反压

- **WHEN** 日志文件写入持续失败（磁盘满或路径失效）
- **THEN** 子进程继续输出不被阻塞，输出仍进入环形缓冲供 tail/follow，
  守护进程记录告警且不退出

#### Scenario: 内存有界

- **WHEN** 子进程持续高速输出远超环形缓冲容量的总日志量
- **THEN** 守护进程 RSS 稳定（仅随配置的缓冲容量变化），不随总输出量
  增长

### Requirement: 日志缓冲超限淘汰与超长行截断

超过字节预算时，appkeeper SHALL 按行进入缓冲的到达顺序从最旧整行开始淘汰
（stdout 与 stderr 统一排序），直到最新内容可容纳；单行本身超过预算时，SHALL 只
保留该行不超过预算的行首前缀（截断到合法 UTF-8 字符边界），并淘汰该程序更旧的行。
内存缓冲的 tail 与实时 follow SHALL 看到同一截断结果；磁盘日志文件与终端回显
SHALL 保留完整原始行。淘汰与截断 MUST NOT 阻塞子进程管道排空或改变订阅者的
Gap/批量投递语义。

#### Scenario: 超预算淘汰最旧整行

- **WHEN** 程序继续输出使 out+err 合计超过预算
- **THEN** 最旧的整行被淘汰，保留最新行；已保留的其他行不被截断

#### Scenario: out/err 共享淘汰顺序

- **WHEN** out 与 err 交错输出并超过预算
- **THEN** 最早进入缓冲的行（无论来自 out 还是 err）先被淘汰

#### Scenario: 单行超过预算保留行首

- **WHEN** 程序输出一行文本自身超过程序的字节预算
- **THEN** 内存缓冲中该行被截断为不超过预算的合法 UTF-8 行首前缀，该程序更旧的行全部
  被淘汰，tail 与 follow 收到同一截断行

#### Scenario: 截断不影响落盘与终端

- **WHEN** 上述超长单行写入时程序配置了日志文件，或运行在带终端回显的 dev 形态
- **THEN** 日志文件与终端回显仍得到完整原始行（未被内存截断影响），内存缓冲受预算约束

#### Scenario: 高速输出不被截断阻塞

- **WHEN** 程序以高速持续输出且反复触发淘汰/截断
- **THEN** 管道排空不因内存缓冲的截断处理停顿，已配置的日志文件照常写入
