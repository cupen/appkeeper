# Spec Delta

## MODIFIED Requirements

### Requirement: dev 命令与声明发现

`ak dev [dir]` SHALL 以 app 声明文件为唯一事实源，在当前终端前台运行声明的整组
程序。`dir` 缺省为 `.`；只在 `dir` 下查找 `appkeeper.toml`，MUST NOT 向上级目录
递归。`-f/--file <路径>` SHALL 显式指定声明文件（文件名不限）。找不到声明文件时
SHALL 以退出码 2 报错并列出查找过的路径，不启动任何进程。

`-e/--env NAME=VALUE`（可重复）SHALL 在解析前替换声明中的占位符，规则与
`compose up` 一致：`${NAME}`、`${NAME:-default}`、`$$`；未传值且无默认值的
`${NAME}` 与 `${program.<名>.<字段>}` 等运行期变量 SHALL 原样保留。

声明的渲染 SHALL 在内存中完成，MUST NOT 写入注册记录或任何快照文件：相对路径
（如 `work_dir`）以声明文件所在目录为基准解析为绝对路径；`command` 单行按 shell
词法拆分为 argv（不经过 shell），首 token 为裸命令名时按提交方环境解析为绝对
路径；`command` 与显式 `args` 互斥的既有校验不变。

`ak dev` SHALL 只接受 `-f/--file`、`-e/--env`、`-v/--verbose`（可重复）、
`--no-webui` 与 `--no-open` 五类专有旗标（全局 `-c` 除外）。注册与内容微调旗标
（`--name`、`--desc`、`--force`、`--json`、`--restart`、`--priority` 等）SHALL
以未知参数用法错误拒绝（退出码 2）。`depends_on` SHALL 只允许引用本次声明内的
程序，引用声明外程序时 SHALL 以校验错误拒绝。

应用名不参与前台运行（无注册）：`[app]` 仅作为程序字段的默认值层，其 `name` /
`desc` SHALL 不影响运行；`name` MUST NOT 与目录名或文件名比对（那是注册记录的
规矩）。

#### Scenario: 缺省目录发现并运行

- **WHEN** 当前目录有含一个 `[program.api]` 的 `appkeeper.toml`，执行 `ak dev`
- **THEN** 该程序被前台启动，其输出出现在当前终端，`ak dev` 持续运行直到程序退出
  或收到信号

#### Scenario: -f 指定任意文件名

- **WHEN** 执行 `ak dev -f /opt/shop/dev.toml`，该文件含合法 app 声明
- **THEN** 声明被装载并前台运行，MUST NOT 要求文件名为 `appkeeper.toml`

#### Scenario: 找不到声明文件

- **WHEN** 在没有任何 `appkeeper.toml` 的目录执行 `ak dev` 或 `ak dev ./empty`
- **THEN** 以退出码 2 报错并列出查找过的路径，不启动任何进程

#### Scenario: -e 替换声明占位符

- **WHEN** 声明含 `${PORT}`、`${MODE:-dev}` 与 `${HOME}`，执行 `ak dev -e PORT=8080`
- **THEN** 子进程环境/参数中 `${PORT}` 为 `8080`、`${MODE:-dev}` 为 `dev`，
  `${HOME}` 原样保留，且变量值不写入任何文件

#### Scenario: 声明的 name 与目录名不同照常运行

- **WHEN** 目录 `shop-dev` 下的声明写 `[app] name = "shop"`，执行 `ak dev shop-dev`
- **THEN** 声明照常装载并运行，MUST NOT 因 `name` 与目录名不一致而拒绝

#### Scenario: 内容与注册旗标被拒绝

- **WHEN** 执行 `ak dev --restart always` 或 `ak dev --name web`
- **THEN** 以退出码 2 报未知参数，不启动任何进程

#### Scenario: 依赖引用声明外程序被拒绝

- **WHEN** 声明的某程序 `depends_on = ["other"]`，而本次声明中没有名为 `other`
  的程序
- **THEN** 以退出码 2 报校验错误并指明未知依赖，不启动任何进程

### Requirement: 无守护运行边界

`ak dev` MUST NOT 联系、启动或隐式拉起守护进程，MUST NOT 打开或监听控制 socket，
MUST NOT 使用控制面 API。守护进程在线或离线 SHALL 不影响 `ak dev` 的可用性。

`ak dev` MAY 伺服内嵌的本地 Web 控制台（见「dev 内嵌 Web 控制台」）。该控制台只
监听回环地址、使用每次运行独立的随机 token，且 MUST NOT 改变本节其余约束：它
MUST NOT 打开或监听控制面 socket、MUST NOT 使用控制面 API、MUST NOT 联系或拉起
守护进程。控制台 MAY 对本次 dev 实例执行程序级控制（start/stop/restart）与声明
的自定义动作；这些操作 MUST 只改变本进程内的运行状态，MUST NOT 触碰注册表、
`app_dir` / `state_dir` 或任何配置文件。

`ak dev` MUST NOT 要求 daemon 配置：缺省不读取任何 daemon 配置文件，程序字段按
`[program.*]` > `[app]` > 内置默认解析。显式传入 `-c/--config` 时，其
`[app-default]` 表 SHALL 参与默认值合并；daemon 运行必需键（`log_dir` 绝对路径、
`socket` 形态、`tcp://` 与 `auth_token` 组合、`webui.listen`）SHALL NOT 在前台
模式下被强制校验。

`ak dev` MUST NOT 创建、修改或删除 `app_dir`、`state_dir`、`log_dir` 下的任何
文件，MUST NOT 写入或清除用户停止记录（`unless-stopped` 的持久记录语义不适用）。

`ak dev` MUST NOT 检测同名注册记录、撞名分类或外部部署链接；与 `app_dir` 中同名
compose app 并存时 SHALL 按声明独立运行自己的一份。多个终端可同时运行同一份
声明，不设单例锁。

#### Scenario: 守护进程离线时直接可用

- **WHEN** 守护进程未启动（控制 socket 不存在），执行 `ak dev -f app.toml`
- **THEN** 声明的程序正常前台运行，MUST NOT 报「守护进程不可达」，MUST NOT 拉起
  守护进程

#### Scenario: 不需要 daemon 配置

- **WHEN** 系统上没有 `/etc/appkeeper/daemon.toml`（或不可读），执行 `ak dev`
- **THEN** 程序按内置默认值正常启动，MUST NOT 因缺少 `log_dir` / `socket` 而拒绝

#### Scenario: 显式 -c 只取 app-default

- **WHEN** 执行 `ak dev -c ./daemon.toml`，该文件 `log_dir = "relative"` 但含
  `[app-default] restart = "always"`
- **THEN** `restart` 默认值生效，`log_dir` 的相对路径 MUST NOT 导致拒绝，也不
  创建日志目录

#### Scenario: 零落盘

- **WHEN** 执行 `ak dev` 并在程序运行后正常停止
- **THEN** `app_dir`、daemon `state_dir`、daemon `log_dir` 下均无本次运行产生的
  文件或目录变化

#### Scenario: 与 daemon 托管的同名 app 并存

- **WHEN** `app_dir` 中已有名为 `web` 的 compose 注册且其程序正在运行，另在另一
  目录用同名声明执行 `ak dev -f web.toml`
- **THEN** `ak dev` 不进入撞名交互、不停止既有程序，按声明启动自己的一份

#### Scenario: 不写用户停止记录

- **WHEN** 某 `unless-stopped` 程序随 `ak dev` 启动后 `ak dev` 被 SIGTERM 停止
- **THEN** daemon 的 `state_dir` 中没有该程序的用户停止记录，后续 daemon 启动
  MUST NOT 因此保持其停止

#### Scenario: 控制台不借道守护进程

- **WHEN** 守护进程离线，执行 `ak dev` 并在浏览器打开其内嵌控制台
- **THEN** 控制台正常返回 dev 实例的状态，`ak dev` 不联系、不拉起守护进程，也不
  创建或监听控制面 socket

## ADDED Requirements

### Requirement: dev 复用守护编排引擎

`ak dev` SHALL 复用守护进程的 `Supervisor` 编排引擎，而不是维护第二套前台循环：
程序状态机、命令队列、排序启动、依赖等待、健康探测、停止与自定义动作执行 SHALL
与守护形态同源实现。宿主差异 SHALL 由显式的宿主 profile 表达，至少覆盖：

- 子进程附着形态：守护为管道 + 日志落盘 + 独立进程组；dev 单程序继承终端 stdio，
  多程序为管道 + `[<名>] ` 前缀且不落盘；
- 启动门槛：dev MUST 启动声明内的全部程序（`restart = "no"` 只表示退出后不重启，
  不阻止首次启动）；守护沿用 `restart.pulls_up`；
- 依赖就绪：dev 要求依赖处于 `running` 且（配置了健康检查时）健康已确认；守护
  只要求 `running`；
- 持久化与注册表：dev MUST NOT 创建 `log_dir` / `state_dir`、MUST NOT 读写
  `state.json`、MUST NOT 扫描 `app_dir` 或产生注册记录；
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

控制台 SHALL 提供读能力（概览、程序列表与详情、WebSocket 状态快照）、程序级
控制（start / stop / restart，语义见「dev 程序控制与自定义动作」）与声明中定义的
自定义动作。控制台后端 SHALL 复用守护形态的路由、投影与推送实现，仅按宿主关闭
注册表与日志相关端点。控制台 MUST NOT 提供移除应用/程序、apply 或 pending 操作：
dev 没有注册记录与暂存变更，这类请求 SHALL 被明确拒绝。状态数据 SHALL 来自本次
dev 运行的 Supervisor 实例（各程序 state / pid / 重启次数 / 最近退出原因 /
command / work_dir / 动作表），且使用与守护控制台相同的投影字段形状。

本版控制台 SHALL NOT 采集或展示程序输出（日志查看为后续变更）；单程序直通 stdio
的既有行为 MUST NOT 改变。

#### Scenario: 默认伺服并打印引导 URL

- **WHEN** 在图形环境执行 `ak dev`，声明含一个持续运行的程序
- **THEN** 终端出现带随机 token 的 `http://127.0.0.1:<端口>/?token=...` URL，
  浏览器打开该 URL 后经换票进入控制台并显示该程序的实时状态

#### Scenario: 端口与 token 每次运行独立

- **WHEN** 连续两次执行 `ak dev`
- **THEN** 两次监听的端口与 token 均可能不同，旧 URL 不能访问新实例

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

- **WHEN** 执行启用控制台的 `ak dev` 并通过控制台执行 start/stop/restart 与动作后
  正常停止
- **THEN** 声明目录、`app_dir`、`state_dir`、`log_dir` 下均无 `ak dev` 自身新增的
  文件（动作命令自身的写入除外）

### Requirement: dev 程序控制与自定义动作

dev 控制台的写请求 SHALL 经 `Supervisor` 的命令队列串行执行，与守护控制台同一
实现：HTTP 处理器 MUST NOT 直接修改 `ManagedProgram`，SHALL 入队并等待结果。

- `start` SHALL 对 `running` / `starting` 的程序返回冲突（409）；其余状态
  （含 `stopped` / `exited` / `fatal`）SHALL 启动并清除 fatal 与内存中的用户
  停止标记。显式 `start` MUST NOT 因依赖尚未就绪而额外拒绝（依赖排序只约束
  自动拉起，与守护形态一致）。
- `stop` SHALL 对活态程序执行停止（同步等待至多 `stop_timeout`）；对已停止/
  已退出/已 fatal 的程序 SHALL 幂等返回「already stopped」，MUST NOT 报错。
- `restart` SHALL 等价于 `stop` 后 `start`。
- 控制台 `stop` 后的程序处于 `Stopped`，MUST NOT 被自动重启策略复活；`ak dev`
  SHALL 保持运行以便再次 `start`。自然结束语义不变：全部程序 `Exited` / `Fatal`
  时 `ak dev` 照旧退出（退出码规则不变）。

自定义动作 SHALL 复用「自定义动作执行契约」（actions 规范）与守护形态同一条
执行路径：同一 program 的同一动作互斥、超时终止进程树、`${...}` 在 spawn 前
替换、工作目录缺省为程序 work_dir、结果与守护宿主同一 `ActionResult` 形状。
动作 SHALL 在独立工作线程执行，MUST NOT 阻塞编排循环；动作完整输出 SHALL 写入
宿主进程日志（`ak dev -v` 时在终端可见），输出尾部 SHALL 随响应返回并在控制台
呈现。dev 不提供控制面：动作命令 MUST NOT 依赖 `ak` 控制命令（需要重启 SHALL
使用控制台的重启入口）；`${daemon.pid}` SHALL 解析为 `ak dev` 进程 pid，其余
`${daemon.*}` SHALL 解析为空串。

#### Scenario: 控制台停止后再次启动

- **WHEN** dev 实例中程序 `web` 运行中，控制台依次请求 stop 与 start
- **THEN** stop 返回成功且 `web` 变为 stopped、`ak dev` 不退出；start 返回成功，
  `web` 以新的 pid 恢复运行

#### Scenario: 控制命令与守护同语义

- **WHEN** 程序已在 running 时请求 start，或已 stopped 时请求 stop
- **THEN** 前者返回 409 与解释性错误，后者幂等返回成功；两者均不改变程序状态

#### Scenario: 动作构建后重启

- **WHEN** 声明动作 `build = "cargo build"`，控制台先执行 `build` 再 restart
- **THEN** 动作返回退出码与输出尾部，restart 后程序运行的是新产物

#### Scenario: 动作不阻塞状态推送

- **WHEN** 一个耗时动作正在执行，另有程序进入 running
- **THEN** 控制台的状态推送仍照常更新，动作结束后返回其结果

#### Scenario: 动作互斥与超时

- **WHEN** 同一动作已在执行中再次调用，或动作超过其 timeout
- **THEN** 前者返回冲突，后者终止动作进程树并返回超时结果；编排循环均未被阻塞

### Requirement: dev 控制台旗标与浏览器打开

`ak dev` SHALL 默认尝试用系统默认浏览器打开控制台 URL；打开失败 SHALL 只告警，
MUST NOT 改变程序运行、退出码或控制台可用性。`--no-webui` SHALL 完全关闭控制台
（不监听、不打印 URL、不打开浏览器）；`--no-open` SHALL 仍然伺服并打印 URL，但
MUST NOT 打开浏览器。未检测到图形会话时 SHALL 跳过打开并保留 URL 输出。

#### Scenario: --no-webui 完全关闭

- **WHEN** 执行 `ak dev --no-webui`
- **THEN** 不监听任何端口、不打印控制台 URL、不启动浏览器，程序行为与既有 dev 一致

#### Scenario: --no-open 只伺服

- **WHEN** 执行 `ak dev --no-open`
- **THEN** 终端仍打印可用 URL，但 MUST NOT 启动浏览器

#### Scenario: 浏览器打开失败只告警

- **WHEN** 默认浏览器启动命令失败
- **THEN** 终端输出告警与 URL，程序继续运行，退出码不受影响
