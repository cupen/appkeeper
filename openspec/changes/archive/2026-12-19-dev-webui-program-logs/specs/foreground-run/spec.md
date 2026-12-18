# Spec Delta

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

本模式不写日志文件：声明中的 `log` 表（`max_size` / `keep`）SHALL 被忽略，
并在出现时于 stderr 打印一次说明。声明中的自定义 action SHALL 被忽略、MUST NOT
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

控制台 SHALL 采集并展示本次运行程序的 stdout/stderr 日志（仅内存、不落盘，见
「dev 程序日志仅存内存环形缓冲」与「dev 控制台的日志查看」）；单程序在控制台
开启时改走管道采集（见「输出与运行身份」）。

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

- **WHEN** 执行启用控制台的 `ak dev` 并通过控制台执行 start/stop/restart 与动作后
  正常停止
- **THEN** 声明目录、`app_dir`、`state_dir`、`log_dir` 下均无 `ak dev` 自身新增的
  文件（动作命令自身的写入除外）

## ADDED Requirements

### Requirement: dev 程序日志仅存内存环形缓冲

`ak dev` SHALL 为每个程序的 stdout 与 stderr 各保留一份有界内存环形缓冲（上限
沿用 daemon `log_buffer_lines` 的默认值，不新增 dev 配置键），作为控制台日志查看
的唯一来源。缓冲 SHALL 跨程序重启累积，随 `ak dev` 退出清空。`ak dev` MUST NOT
为程序输出创建、写入或轮转任何日志文件，MUST NOT 在 `app_dir` / `state_dir` /
`log_dir` 下产生文件或目录变化。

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

### Requirement: dev 控制台的日志查看

`ak dev` 的控制台 SHALL 提供程序日志查看：按程序与流（out/err）查询历史 tail 并
follow 新行，语义与守护控制台一致。日志 SHALL 来自本次 dev 实例的内存环形缓冲，
MUST NOT 读取日志文件；`--no-webui` 时不伺服控制台，不要求采集日志。

#### Scenario: 控制台查看单程序日志

- **WHEN** 默认 `ak dev` 的单程序向 stdout 与 stderr 各写入内容，用户打开该程序
  详情
- **THEN** 日志查看器分别可读到 out 与 err 两流的内容

#### Scenario: 日志查看不要求落盘

- **WHEN** 在默认 `ak dev` 中查看日志并使其 follow
- **THEN** 日志可见且跟随更新，声明目录与 `app_dir` / `state_dir` / `log_dir`
  均无日志文件产生
