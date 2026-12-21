# foreground-run Delta: dev-tree-logs-parity

## REMOVED Requirements

### Requirement: 输出与运行身份

**Reason**: 输出采集与终端形态由 `ak dev` 自身 stdio 是否为终端决定（与是否启用
控制台无关），且 `log` 表不再被忽略；旧表述按 `--no-webui` 在继承 stdio 与管道
采集间切换并与「日志一致」目标冲突，改写为「输出采集与终端形态」与「dev 日志表
生效」两条需求。
**Migration**: 新行为见本变更 ADDED 的「输出采集与终端形态」与「dev 日志表生效」；
服务/工具若依赖 `--no-webui` 下的继承 stdio 形态，改为依赖终端/非终端形态判定。

### Requirement: dev 程序日志仅存内存环形缓冲

**Reason**: dev 日志采集统一走共享 pump，落盘由 `log.file` 开关决定（缺省仍为
仅内存、不落盘），缓冲容量沿用共享日志缓冲配置；旧需求写死“仅存内存、不落盘”与
新开关和统一管道冲突。
**Migration**: 新行为见本变更 ADDED 的「dev 程序日志采集与落盘」与「dev 日志表
生效」；默认配置下仍零落盘。

## ADDED Requirements

### Requirement: 输出采集与终端形态

`ak dev` SHALL 捕获并回显每个程序的 stdout/stderr。单程序在 `ak dev` 自身 stdin
与 stdout 均为终端时 SHALL 运行于独立 pty/session（子进程检测到 TTY、独立进程组；
stdout/stderr 合并归入 out 流），否则以管道采集并原样转发（子进程 stdout 非
TTY）；两形态均不加前缀、完整行进内存环形缓冲。多程序 SHALL 经管道按行加
`[<名>] ` 前缀并保留原始行。所有程序拥有独立进程组；生命周期事件只写 stderr；
声明中的 `log` 表不再被忽略。

#### Scenario: 单程序终端形态经 pty 采集并回显

- **WHEN** 声明只有一个程序且 `ak dev` 运行在终端上，该程序向 stdout 写入内容
- **THEN** 子进程检测到 TTY 且拥有独立进程组，输出原样即时出现在终端且不带
  `[name] ` 前缀，完整行可从控制台日志查询读到

#### Scenario: 单程序非终端形态管道直通

- **WHEN** 声明只有一个程序且 `ak dev` 的 stdout 被重定向到文件或管道
- **THEN** 子进程检测到 stdout 不是 TTY，输出字节原样写入重定向目标、不加前缀，
  完整行进入内存环形缓冲，`ak dev` 透传该程序的退出码

#### Scenario: --no-webui 不改变采集形态

- **WHEN** 声明只有一个程序且执行 `ak dev --no-webui`
- **THEN** 终端形态仍经 pty 回显并进入环形缓冲（非终端形态仍经管道），不创建控制台
  端口，输出与无 `--no-webui` 时一致

#### Scenario: 多程序逐行加前缀

- **WHEN** 声明有 `web` 与 `api` 两个程序且两者都向 stdout 输出
- **THEN** 输出行分别以 `[web] ` 与 `[api] ` 前缀出现，交错的整行不被打断

#### Scenario: 生命周期事件走 stderr

- **WHEN** 某程序启动后崩溃并进入重启退避
- **THEN** starting/exited/restarting 事件出现在 stderr，程序的 stdout 中不含
  这些事件，控制台的程序日志中也不含这些事件

#### Scenario: 自定义 action 被忽略并提示

- **WHEN** 声明含 `[program.<名>.action.rebuild]`
- **THEN** `ak dev` 照常运行，MUST NOT 执行该 action，stderr 打印一次「本模式不
  提供自定义 action」的说明

### Requirement: dev 日志表生效

`ak dev` SHALL 按声明的 `log` 表执行：`file` 缺省为 false（不建不写日志文件、
不轮转），`file = true` 时写 `{声明目录}/.appkeeper/logs/{name}.out.log` 与
`.err.log` 并按 `max_size`/`keep` 轮转；`file = false` 时轮转参数被接受但无效果；
不再打印 log 表被忽略的提示。

#### Scenario: 日志表关闭落盘时不写文件

- **WHEN** 声明中某程序设置了 `log = { max_size = "10MB" }` 且未设置 `file`
- **THEN** 不创建日志文件、不轮转，stderr 不打印「log 表被忽略」的说明

#### Scenario: 日志表开启落盘时写文件并轮转

- **WHEN** 声明中某程序设置了 `log = { file = true, max_size = "1KB", keep = 1 }`
- **THEN** 输出写入 `{声明目录}/.appkeeper/logs/{name}.out.log`，超过阈值后按
  `max_size`/`keep` 轮转

### Requirement: dev 程序日志采集与落盘

`ak dev` SHALL 为每个程序的 stdout 与 stderr 采集输出，各保留一份有界内存环形缓冲
（容量沿用共享日志缓冲配置），作为控制台日志查询与跟随的唯一来源；缓冲 SHALL 跨
程序重启累积、随 `ak dev` 退出清空。落盘由 `log` 表的 `file` 开关决定（见「dev
日志表生效」）；`ak dev` MUST NOT 在 daemon 的 `app_dir` / `state_dir` / `log_dir`
下产生文件或目录变化。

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

#### Scenario: 默认零落盘

- **WHEN** 执行 `ak dev` 且声明未设置 `log.file = true`，程序产生输出后正常停止
- **THEN** 不创建任何日志文件，声明目录与 `app_dir` / `state_dir` / `log_dir` 均无
  日志文件产生

#### Scenario: 开启落盘写到声明目录并按策略轮转

- **WHEN** 声明设置 `log = { file = true, max_size = "1KB", keep = 1 }` 并执行 `ak dev`
- **THEN** 输出写入 `{声明目录}/.appkeeper/logs/{name}.out.log` / `.err.log`，超过
  阈值时轮转为 `.1.gz` 并最多保留 1 份归档，daemon 的 `log_dir` 无变化

## MODIFIED Requirements

### Requirement: 信号与退出码

Unix 上 `ak dev` SHALL 捕获 SIGINT、SIGTERM、SIGQUIT 与 SIGHUP；Windows 上 SHALL
捕获 Ctrl+C 与 Ctrl+Break。收到终止信号后 SHALL：停止一切重启与退避调度 → 按启动
逆序停止全部程序（先向程序的进程组/作业请求优雅终止）→ 等待每个程序的**整棵进程
树**退出（直接子进程被回收且进程组/job 内无进程；`stop_timeout` 为整树预算，超时
后强杀整棵树并等待清空）→ 全部受管进程树回收后以退出码 130 退出。等待期间 MUST
NOT 遗留存活的受管后代进程。终端形态下终端的 Ctrl+C SHALL 先由 `ak dev` 接收并将
SIGINT 转发给单程序的进程组（还原终端直接送达子进程的语义），随后仍按上述顺序
请求优雅终止；非终端与多程序形态同样由 `ak dev` 接收终止信号并转发给各程序组。

停机过程中重复收到终止信号 SHALL 保持幂等：不重复停止、不缩短既定
`stop_timeout`、不升级为立即强杀。

退出码 SHALL 遵循：

- 0：全部程序以期望码结束（每一程序的退出码都在其 `exit_codes` 内）。
- 130：经信号优雅停机完成。
- 1：程序 `fatal` 导致中止；或多程序声明中任一程序以非期望码结束。
- 单程序声明：程序结束且不再重启后，`ak dev` SHALL 以该程序的退出码退出；程序
  被信号终止时以 128 加信号号退出。程序进入 `fatal` 时仍为 1。
- 2：配置、声明解析、用法错误或 root 拒绝。

前台模式不产生「守护进程不可达」，退出码 3 MUST NOT 被使用。

#### Scenario: SIGTERM 逆序优雅停机

- **WHEN** `ak dev` 运行中收到 SIGTERM，且 `web` 先于 `worker` 启动
- **THEN** `worker` 先被停止、`web` 后被停止，全部进程树回收后 `ak dev` 以 130 退出

#### Scenario: Ctrl+C 返回 130

- **WHEN** 单程序终端形态运行中按下 Ctrl+C
- **THEN** `ak dev` 将 SIGINT 转发给程序进程组并请求优雅终止，等待整棵进程树退出后
  以 130 退出

#### Scenario: 超时后强制终止

- **WHEN** 某程序忽略优雅终止信号
- **THEN** 到达 `stop_timeout` 后该程序连同整个进程组（含孙进程）被强制终止并等待
  清空，`ak dev` 仍以 130 退出，不遗留受管子进程

#### Scenario: 孙进程无视信号时等待后强杀

- **WHEN** 单程序派生的孙进程忽略 SIGINT/SIGTERM 且仍存活
- **THEN** 即使直接子进程已退出，`ak dev` 仍等待该孙进程直到 `stop_timeout` 后
  将其强杀并确认退出，随后才以 130 退出

#### Scenario: 重复信号保持幂等

- **WHEN** 停机等待期间再次收到 SIGTERM 或 SIGQUIT
- **THEN** 当前停机流程继续，不重复停止、不缩短剩余等待时间

#### Scenario: 配置错误退出 2

- **WHEN** 声明含未知字段或非法身份，执行 `ak dev`
- **THEN** 以退出码 2 退出，不启动任何进程

#### Scenario: fatal 中止退出 1

- **WHEN** 运行期间某程序启动重试耗尽进入 `fatal`
- **THEN** 其余程序被停止，`ak dev` 以退出码 1 退出

#### Scenario: 单程序透传退出码

- **WHEN** 单程序声明（`restart = "no"`）的程序以退出码 3 结束
- **THEN** `ak dev` 以退出码 3 退出

#### Scenario: 单程序被信号终止

- **WHEN** 单程序声明的程序被 SIGKILL 杀死（信号 9）
- **THEN** `ak dev` 以退出码 137 退出

#### Scenario: 多程序非期望码退出 1

- **WHEN** 两个程序均声明 `restart = "no"`，其一以退出码 1 结束、另一以 0 结束
- **THEN** 两者都结束后 `ak dev` 以退出码 1 退出

#### Scenario: 全部期望码退出 0

- **WHEN** 声明中所有程序均以期望退出码自然结束且无 fatal
- **THEN** `ak dev` 以退出码 0 退出

#### Scenario: 不使用退出码 3

- **WHEN** 在守护进程离线时执行 `ak dev` 且声明合法
- **THEN** 程序正常运行，MUST NOT 因守护不可达以 3 退出

### Requirement: dev 复用守护编排引擎

`ak dev` SHALL 复用守护进程的 `Supervisor` 编排引擎，而不是维护第二套前台循环：
程序状态机、命令队列、排序启动、依赖等待、健康探测、停止与自定义动作执行 SHALL
与守护形态同源实现。宿主差异 SHALL 由显式的宿主 profile 表达，至少覆盖：

- 子进程附着形态：每个程序均运行在独立进程组（Windows 为独立作业对象）中；守护
  为管道采集；dev 单程序在 `ak dev` 是终端时为 pty/session、非终端时为管道，
  多程序为管道 + `[<名>] ` 前缀；所有形态输出统一进入共享日志泵与内存环形缓冲，
  落盘与轮转由 `log.file` 决定（dev 日志目录为声明目录下的 `.appkeeper/logs/`）；
- 启动门槛：dev MUST 启动声明内的全部程序（`restart = "no"` 只表示退出后不重启，
  不阻止首次启动）；守护沿用 `restart.pulls_up`；
- 依赖就绪：dev 要求依赖处于 `running` 且（配置了健康检查时）健康已确认；守护
  只要求 `running`；
- 持久化与注册表：dev MUST NOT 创建 `log_dir` / `state_dir`、MUST NOT 读写
  `state.json`、MUST NOT 扫描 `app_dir` 或产生注册记录；开启 `log.file` 时仅写
  声明目录下的 `.appkeeper/logs/`，仍不得触碰 daemon 的 `log_dir`；
- 生命周期：dev 在全部程序 `exited` / `fatal` 或收到终止信号时结束；守护持续
  运行；
- 停机顺序：dev 按本次启动顺序的逆序停止；守护保持既有 priority 逆序；
- 轮询节奏：dev 保持既有前台手感（短周期），守护使用配置的
  `monitor_interval`。

`ak dev` SHALL NOT 因此联系或监听控制面：Supervisor 以进程内实例运行，不绑定
控制 socket、不伺服 `/v1`、不联系或拉起守护进程。终端呈现（状态转移行、逐行
前缀、状态行不混入程序 stdout）SHALL 由 dev 宿主负责并保持既有格式；dev MUST
NOT 启动指标采样，其投影的指标字段保持为空/零且 MUST NOT 伪造数值。

#### Scenario: 同一状态机与投影

- **WHEN** 同一份声明分别以 `ak dev` 和守护形态运行，程序进入 running 后再退出
- **THEN** 两边的 state / pid / 重启次数 / 最近退出原因字段含义一致，dev 控制台
  投影与守护控制台同一形状

#### Scenario: dev 启动不套用守护拉起门槛

- **WHEN** 声明中的程序为 `restart = "no"`（或未声明），执行 `ak dev`
- **THEN** 程序照常首次启动（既有前台语义），仅退出后不自动重启

#### Scenario: dev 依赖等待包含健康确认

- **WHEN** `worker` 依赖配置了健康检查的 `web`，`web` 已 running 但尚未健康确认
- **THEN** `worker` 保持等待，直到 `web` 健康确认后才启动

#### Scenario: 进程内实例不触达注册表与控制面

- **WHEN** 守护进程离线，执行 `ak dev` 并观察其控制台
- **THEN** 不创建控制 socket、不产生 `app_dir` / `state_dir` 文件，控制台状态来自
  本次进程内 Supervisor 实例

#### Scenario: 终端呈现保持既有格式

- **WHEN** dev 中某程序启动、退出重启、进入 fatal 或 unhealthy
- **THEN** stderr 出现与既有前台一致的 `[<名>] …` 状态行，多程序输出仍逐行加
  前缀，状态行不混入程序 stdout

### Requirement: dev 内嵌 Web 控制台

`ak dev` SHALL 默认在启动程序的同时伺服一个内嵌本地 Web 控制台，供浏览器查看并
控制本次前台运行的程序。控制台 SHALL 只绑定 `127.0.0.1` 的临时端口（由系统
分配），MUST NOT 绑定通配地址或对外网卡；每次运行 SHALL 生成新的随机 token，并
打印带 `?token=` 引导参数的 URL。控制台 SHALL 随 `ak dev` 退出而关闭，MUST NOT
写任何文件、MUST NOT 注册应用、MUST NOT 改变 `ak dev` 的退出码。

控制台 SHALL 提供读能力（概览、程序列表与详情、程序日志、WebSocket 状态快照与
日志订阅）、程序级控制（start / stop / restart，语义见「dev 程序控制与自定义
动作」）与声明中定义的自定义动作。控制台后端 SHALL 复用守护形态的路由、投影与
推送实现，仅按宿主关闭注册表相关端点。控制台 MUST NOT 提供移除应用/程序、apply
或 pending 操作：dev 没有注册记录与暂存变更，这类请求 SHALL 被明确拒绝。状态
数据 SHALL 来自本次 dev 运行的 Supervisor 实例（各程序 state / pid / 重启次数 /
最近退出原因 / command / work_dir / 动作表），且使用与守护控制台相同的投影字段
形状。

控制台 SHALL 展示本次运行程序的内存环形缓冲日志（与是否落盘无关，见「dev 程序
日志采集与落盘」与「dev 控制台的日志查看」）；所有形态的输出采集见「输出采集与
终端形态」。

#### Scenario: 默认伺服并打印引导 URL

- **WHEN** 在图形环境执行 `ak dev`，声明含一个持续运行的程序
- **THEN** 终端出现带随机 token 的 `http://127.0.0.1:<端口>/?token=...` URL，
  浏览器打开该 URL 后经换票进入控制台并显示该程序的实时状态

#### Scenario: 端口与 token 每次运行独立

- **WHEN** 连续两次执行 `ak dev`
- **THEN** 两次监听的端口与 token 均可能不同，旧 URL 不能访问新实例

#### Scenario: 控制台查看程序日志

- **WHEN** 默认 `ak dev` 中单程序向 stdout 写入内容，用户打开该程序详情
- **THEN** 日志查看器显示这些行，并可 follow 程序随后输出的新行

#### Scenario: 控制台执行程序控制与自定义动作

- **WHEN** 控制台加载 dev 实例，先 `stop` 某程序再 `restart`，随后执行声明的
  `build` 动作
- **THEN** 三个请求均成功并返回结果，程序在 stop 后显示 stopped、restart 后重新
  以新 pid 运行，动作返回退出码与输出尾部

#### Scenario: 不支持的操作被拒绝

- **WHEN** 对 dev 实例请求移除应用/程序、`/api/apply` 或 `/api/pending`
- **THEN** 返回明确错误（不支持的 dev 操作），程序状态与任何注册记录均不变

#### Scenario: 随 dev 退出关闭

- **WHEN** `ak dev` 因程序全部退出、fatal 或 Ctrl+C 结束
- **THEN** 控制台端口停止监听，进程正常退出且退出码与未启用控制台时一致

#### Scenario: 不落盘

- **WHEN** 执行启用控制台的 `ak dev`（未设置 `log.file = true`）并通过控制台执行
  start/stop/restart 与动作后正常停止
- **THEN** 声明目录、`app_dir`、`state_dir`、`log_dir` 下均无 `ak dev` 自身新增的
  文件（动作命令自身的写入除外）
