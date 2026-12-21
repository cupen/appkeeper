## MODIFIED Requirements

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

## ADDED Requirements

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
