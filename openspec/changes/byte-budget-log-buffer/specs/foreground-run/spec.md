## MODIFIED Requirements

### Requirement: 输出与运行身份

声明只有 1 个程序时：

- 控制台开启（默认，即未传 `--no-webui`）下，子进程 stdout/stderr SHALL 经
  `ak dev` 的管道采集：读到的原始字节流 SHALL 即时回显到终端（不加前缀），完整行
  SHALL 进入该流的内存环形缓冲；子进程的 stdout/stderr MUST NOT 是终端（不检测到
  TTY），stdin SHALL 仍继承终端。子进程 MUST NOT 另建进程组——与 `ak dev` 同组，
  按 pid 停机——终端 Ctrl+C 仍同时送达子进程与 `ak dev`。
- 控制台关闭（`--no-webui`）下，子进程的 stdout/stderr SHALL 直接继承 `ak dev` 的
  stdio（不转发、不加前缀、不接管），子进程 MUST NOT 另建进程组，以保留 TTY 检测
  与行缓冲语义。

声明有多个程序时，两路输出 SHALL 经管道按行转发，每行以 `[<程序名>] ` 前缀标识
归属（与 `ak log` 多程序渲染一致）；不足一行的残留 SHALL 在程序退出时 flush；
控制台开启时每一行同时进入该程序对应流的内存环形缓冲。

`ak dev` 自身的生命周期事件（starting / running / exited / restarting /
unhealthy / stopping）SHALL 写 stderr，MUST NOT 混入程序 stdout，MUST NOT 进入
控制台的程序日志。

本模式不写日志文件：声明中 `log` 表的轮转字段（`max_size` / `keep`）SHALL 被忽略，
并在出现时于 stderr 打印一次说明；`log.buffer_size` 仍 SHALL 作为内存缓冲的字节
上限生效（见「dev 程序日志仅存内存环形缓冲」）。声明中的自定义 action SHALL 被忽略、MUST NOT
被执行，并在出现时于 stderr 打印一次说明。

#### Scenario: 单程序默认管道采集并回显

- **WHEN** 声明只有一个程序且执行不带 `--no-webui` 的 `ak dev`，该程序向 stdout
  写入内容
- **THEN** 输出原样即时出现在终端且不带 `[name] ` 前缀，子进程的 stdout 不是
  TTY，同时这些行可从控制台的日志查询读到

#### Scenario: 单程序直通 stdio

- **WHEN** 声明只有一个程序且执行 `ak dev --no-webui`
- **THEN** 输出原样出现在终端，未加 `[name] ` 前缀，子进程仍检测到 TTY

#### Scenario: 多程序逐行加前缀

- **WHEN** 声明有 `web` 与 `api` 两个程序且两者都向 stdout 输出
- **THEN** 输出行分别以 `[web] ` 与 `[api] ` 前缀出现，交错的整行不被打断

#### Scenario: 生命周期事件走 stderr

- **WHEN** 某程序启动后崩溃并进入重启退避
- **THEN** starting/exited/restarting 事件出现在 stderr，程序的 stdout 中不含
  这些事件，控制台的程序日志中也不含这些事件

#### Scenario: 日志表被忽略

- **WHEN** 声明中某程序设置了 `log = { max_size = "10MB" }`
- **THEN** 不创建日志文件、不轮转，stderr 打印一次该表在前台模式被忽略的说明

#### Scenario: 自定义 action 被忽略并提示

- **WHEN** 声明含 `[program.<名>.action.rebuild]`
- **THEN** `ak dev` 照常运行，MUST NOT 执行该 action，stderr 打印一次「本模式不
  提供自定义 action」的说明

### Requirement: dev 程序日志仅存内存环形缓冲

`ak dev` SHALL 以内存字节预算为每个程序保留 stdout 与 stderr 的最近日志（两流
共享同一预算；默认 2MB = 2×1024² 字节，可由声明 `log.buffer_size` 覆盖，`-c` 的
`[app-default]` 可提供默认），作为控制台日志查看的唯一来源。预算按日志文本 UTF-8
字节计数；缓冲 SHALL 跨程序重启累积，随 `ak dev` 退出清空。`ak dev` MUST NOT 为
程序输出创建、写入或轮转任何日志文件，MUST NOT 在 `app_dir` / `state_dir` /
`log_dir` 下产生文件或目录变化。超限淘汰与超长行截断 SHALL 与 log-management 的
字节预算语义一致（dev 无磁盘文件，终端回显仍保留完整原文）。

#### Scenario: 历史 tail 来自内存

- **WHEN** 某程序向 stdout 输出多行后请求最近 N 行日志
- **THEN** 返回最近 N 行，且不包含 `ak dev` 的生命周期事件

#### Scenario: 重启后缓冲累积

- **WHEN** 程序崩溃并被 `ak dev` 重启后再次输出
- **THEN** 缓冲中仍保留重启前的行，新行追加在后

#### Scenario: 实时 follow 推送新行

- **WHEN** 控制台处于日志 follow 状态时程序输出新行
- **THEN** 新行在进入环形缓冲的同时推送给客户端

#### Scenario: 退出即清空

- **WHEN** 一次 `ak dev` 结束并启动新的 `ak dev` 实例
- **THEN** 新实例看不到上一次运行的程序日志

#### Scenario: dev 默认字节预算

- **WHEN** 声明未设置 `log.buffer_size`，某程序的 out+err 合计输出超过 2×1024² 字节
- **THEN** 该程序的内存缓冲保留文本不超过 2×1024² 字节（两流合计），保留最新内容

#### Scenario: dev 声明覆盖预算

- **WHEN** 声明中 `web` 写 `log.buffer_size = "1MB"`、`api` 未写
- **THEN** `web` 的 out+err 合计预算为 1×1024² 字节，`api` 仍为默认 2×1024² 字节
