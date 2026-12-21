# control-plane Specification

## Purpose

定义 appkeeper 的本地控制平面：守护进程暴露的 HTTP JSON API（端点、鉴权、错误码）与映射到该 API 的 CLI 控制命令（含退出码约定），使用户可以查询和操控运行中的守护进程。

## Requirements

### Requirement: 本地 HTTP API

守护进程 SHALL 在**控制端点**上提供 JSON API，控制端点由 `[daemon] socket` 决定且恰为两种形态之一：

- **本地 IPC 形态**（缺省）：本地 Unix domain socket（Windows 上为命名管道）；
- **TCP 形态**：`socket = "tcp://host:port"` 声明的 TCP 端点。

同一守护进程同一时刻 SHALL 只监听其中一种形态。端点上承载的协议仍为 HTTP/1.1：端点集合、请求与响应结构、状态码语义均不因形态而改变。API SHALL 提供以下端点：

- `GET /v1/health`：守护进程存活探测
- `GET /v1/status`：守护进程信息与全部程序的状态汇总
- `GET /v1/programs`：程序列表
- `GET /v1/programs/{name}`：单个程序详情（所属应用、状态、pid、存活时长、重启/退出计数、健康状态、等待原因、CPU 利用率与驻留内存（可空，metrics 能力口径）、stdout/stderr 日志输出速率）
- `POST /v1/programs/{name}/start` / `stop` / `restart`
- `POST /v1/programs/{name}/remove`：移除散装程序记录（仅 `standalone` 程序；app 内程序返回 400/409 并提示改 compose 声明）
- `POST /v1/programs/{name}/signal`：向该程序的子进程投递白名单信号，请求体指定信号名
- `POST /v1/programs/{name}/actions/{action}`：执行该程序声明的自定义动作，同步等待至完成或超时，返回退出码、耗时与截断输出
- `POST /v1/apps/{name}/start` / `stop` / `restart`：app 级扇出动作，按启动排序（停止为逆序）作用于该 app 全部程序，返回逐程序结果
- `GET /v1/programs/{name}/logs`：按 `stream=out|err`、`tail=N` 查询日志
- `POST /v1/reload`：重扫配置并检出待应用变更，返回 pending 预览（不应用）
- `GET /v1/pending`：查询当前待应用变更（逐程序 changed 清单、app 级注册变化、不可热更字段提示、检出错误）
- `POST /v1/apply`：应用待应用变更，请求体可指定范围（app、program）与 `restart` 布尔参数，返回逐程序结构化结果
- `POST /v1/shutdown`：停止全部程序并退出守护进程

程序详情与状态汇总中的指标字段为增量扩展：仅新增可空字段，既有字段名与
语义不变，既有消费者（含 CLI 控制命令）行为不受影响。

程序投影 SHALL 新增 `standalone` 布尔字段：散装程序（`app_dir/adhoc/` 记录）为
`true`，其 `app` 字段为空字符串（不表示任何 app）；compose 产物为 `false` 且
`app` 非空。该字段随 `ProgramInfo` 同源导出到 `/v1/status`、`/v1/programs`、
`/api/*` 与 WS 帧，不得只在其中一处出现。`/v1/apps/<name>/*` 的 app 级扇出
MUST NOT 把散装程序当作 app 展开；散装程序只经程序面端点（`/v1/programs/{name}/*`）
寻址。

程序投影 SHALL 以 `app`（所属应用名，散装程序为空字符串）与 `name`（程序名）为标识，MUST NOT 含独立的显示名字段 `app_name`。`description` 键名与语义不变（所属记录的 `desc`；散装程序没有所属记录，为 `null`）。新增可空字段 `program_desc`：程序自己声明的 `desc`（`[program.<name>] desc`；旧版写在散装记录 `[app]` 表里的 `desc` 视同声明），未声明为 `null`。程序说明的展示 SHALL 取 `program_desc`，未声明时取 `description`。上述字段随程序投影同源导出到 `/v1/status`、`/v1/programs`、`/api/*` 与 WS 帧，不得只在其中一处出现。

CLI 的目标文法 `<program>` / `<app>/<program>` / `<app>/all` SHALL 由客户端解析后
映射到既有端点：程序目标（含 `<app>/<program>`）走 `/v1/programs/<program>/*`；
`remove` 的散装程序目标走 `/v1/programs/<program>/remove`；仅 `<app>/all` 走
`/v1/apps/<app>/*`。API 本身不新增范围语法，也不接受 `all` 作为程序名。

#### Scenario: 状态汇总可查询

- **WHEN** 向运行中的守护进程请求 `GET /v1/status`
- **THEN** 返回 JSON，包含守护进程信息与每个程序的名称、状态、pid 与 unhealthy 标记

#### Scenario: reload 返回 pending 预览

- **WHEN** app 配置修改后向运行中的守护进程请求 `POST /v1/reload`
- **THEN** 返回 pending 预览 JSON（含变更程序清单），无任何程序被停止或重启

#### Scenario: pending 可独立查询

- **WHEN** 配置存在未应用的变更时请求 `GET /v1/pending`
- **THEN** 返回逐程序 changed 清单与 app 级注册变化；无变更时返回空清单

#### Scenario: apply 带范围与 restart 参数

- **WHEN** 请求 `POST /v1/apply`（body 含 `{"app": "A", "restart": false}`）
- **THEN** 仅应用 app A 的 pending，返回逐程序 changed/action/result 的 JSON

#### Scenario: 非法状态转换被拒绝

- **WHEN** 对已经 `running` 的程序发送 `POST /v1/programs/{name}/start`
- **THEN** 返回 409 与解释性错误，程序状态不受影响

#### Scenario: 未知程序返回 404

- **WHEN** 请求不存在的程序名
- **THEN** 返回 404 与错误信息

#### Scenario: shutdown 优雅退出

- **WHEN** 发送 `POST /v1/shutdown`
- **THEN** 守护进程按关闭流程停止全部程序后进程退出

#### Scenario: 详情含指标且向后兼容

- **WHEN** 请求 `GET /v1/programs/{name}` 且该程序运行中
- **THEN** 详情含可空的 cpu_percent、mem_bytes 与日志速率字段；不带新
  字段消费旧 JSON 的既有客户端仍能解析全部既有字段

#### Scenario: app 扇出动作

- **WHEN** 请求 `POST /v1/apps/gateway/start`
- **THEN** gateway 的全部程序按排序规则启动，返回逐程序结果；未知 app 返回 404

#### Scenario: 执行自定义动作

- **WHEN** 请求 `POST /v1/programs/api/actions/flush`
- **THEN** 动作同步执行，返回含退出码、耗时、是否超时与输出尾部的 JSON；未知动作名返回 404

#### Scenario: 动作执行中冲突

- **WHEN** 同一程序的同名动作执行中再次请求
- **THEN** 返回 409 与冲突说明，原执行不受影响

#### Scenario: signal 投递

- **WHEN** 请求 `POST /v1/programs/web/signal`（body `{"signal": "USR1"}`）
- **THEN** 信号投递给该程序子进程并返回成功；非白名单信号返回 400 与白名单说明

#### Scenario: 守护进程不监听任何控制面 TCP 端口

- **WHEN** 守护进程以缺省（本地 IPC 形态）配置启动完成
- **THEN** 进程不监听任何控制面 TCP 端口；运维可直接用
  `curl --unix-socket <socket 路径> http://localhost/v1/status` 查询状态

#### Scenario: TCP 形态提供同一套端点

- **WHEN** 配置 `socket = "tcp://127.0.0.1:7310"` 且携带正确 token 请求 `GET /v1/status`
- **THEN** 返回与本地 IPC 形态字节等价的 JSON；端点集合、状态码与错误语义不因形态改变

#### Scenario: 散装程序投影

- **WHEN** 存在由 `ak run` 注册的散装程序 `agent`，请求 `GET /v1/status` 或 `GET /v1/programs/agent`
- **THEN** 该程序投影的 `standalone` 为 true、`app` 为空字符串；compose 产物保持 `standalone: false` 且 `app` 非空

#### Scenario: 投影携带所属 app 的显示名

> 标题为既有场景锚点；独立的显示名已移除，投影只携带标识与说明。

- **WHEN** app `shop-web` 声明 `[app] desc = "面向顾客的 Web 前端"`，其程序 `api` 另写 `[program.api] desc = "订单接口"`，另有程序表写 `desc = "本机采集代理"` 的散装程序 `agent`，请求 `GET /v1/status`
- **THEN** `api` 行的 `program_desc` 为「订单接口」，`shop-web` 其余程序行的 `program_desc` 为 `null`，它们的 `description` 均为「面向顾客的 Web 前端」；`agent` 行的 `program_desc` 为「本机采集代理」；各程序行均不含 `app_name` 键

### Requirement: CLI 控制命令

单二进制 SHALL 同时承担守护进程与客户端两种角色。守护进程 SHALL 由显式子命令族 `ak daemon`（`start` / `install` / `uninstall` / `shutdown`）运行；客户端动词分工：`ak start` 启动已注册的程序/app（与 `stop` 对偶），`ak run` 仅承载 ad-hoc 注册（注册并跑一个新的命令行），SHALL NOT 承载任何守护入口语义：

- `daemon start` 为唯一守护运行入口：缺省后台拉起、就绪即返回；`daemon start --foreground` 前台运行（Ctrl+C / SIGTERM 优雅停机）；裸 `ak daemon` 以退出码 2 报 usage 错误并列出子命令。后台形态与拉起协议见 `background-daemon` 能力规范；
- `start <target>` 为启动形态（与 `stop`/`restart`/`apply` 同构的统一目标文法）：`<program>` 启动该程序（app 内程序或散装程序），`<app>/<program>` 启动指定 app 下的该程序，`<app>/all` 按既定顺序扇出启动整个 app。单 token MUST NOT 隐式按 app 解析——若该名字只是应用名而无同名程序，返回未知程序并提示改用 `<app>/all`。`<app>` 仅指 **compose 建立并管理的进程组**（`compose up`/compose 注册的产物），散装程序不能作为 `<app>/all` 的目标。语义与控制面动作一致（经本地 API 操作守护进程；对已 `running` 程序启动返回 409，未知 app/程序返回 404）。第二位置 `<app> <program>` MAY 作为 `<app>/<program>` 的等价旧形式；
- run 的 ad-hoc 形态（`-- <命令行>` 或 `--cmd "<字符串>"`，二选一）：命令行由守护进程注册并立即生效，注册落盘顺序为「先启动成功、后落盘」（语义见 `app-registry` 能力规范）；ad-hoc 的命名参数为 `--name <程序名>`（`--id` 不是合法参数），`--desc <说明>` 写入该程序表的 `desc`，只创建**散装程序**（不属于任何 app，应用名在投影中为空），未给时按命令 stem 自动命名并排重（语法、冲突与 `--force` 语义见 `app-registry`）；`--app` 不再是合法参数，`app/program` 复合名同样不被接受；
- 守护形态的 `run`（裸 `run`、`run --detach`、仅带 `--config` 的 `run`）SHALL 被移除并在参数解析前拦截：以退出码 2 失败，错误提示按形态分流——`--detach` 形态提示改用 `ak daemon start`；仅带 `--config` 的形态（systemd 旧 ExecStart 特征）SHALL 额外提示用 `ak daemon install --force --now` 重新生成 unit（见 `service-registration`）。

`run` 的 ad-hoc 形态与 `start` 的全部形态 SHALL 统一为 daemon-first：CLI SHALL NOT 自行读写注册目录或自行拉起/操作进程，而是把意图交给守护进程，由守护进程完成启动与（ad-hoc 形态的）落盘，并把结果回传 CLI。`start` 与 ad-hoc `run` SHALL 阻塞等待守护进程返回最终结果为止，MUST NOT 提前退出。守护进程离线时两者的全部形态 SHALL 输出不可达提示并以退出码 3 退出，MUST NOT 隐式后台拉起守护进程。

`start` 与 ad-hoc `run` 的每种形态 SHALL 返回并打印所涉程序的 `{程序名, 配置路径, PID}`：单程序形态（含散装程序）输出一行；app 扇出形态（`ak start <app>/all`）输出逐程序一行（含程序名、配置路径、PID 与结果状态），全部程序成功才以 0 退出，任一程序失败则以非零码退出并逐项列出失败者与原因。`start` 与 `run` SHALL 支持 `--json` 输出等价的机器可读结构（单程序对象 / 扇出数组），供脚本消费。

`run` 失败时（命令无法解析、启动失败、健康探测未通过、落盘失败等）SHALL 在 stderr 明确展示守护进程回传的错误信息，退出码遵循既有约定（配置/解析类 2、一般错误 1、守护不可达 3），且 MUST NOT 因失败在 `app_dir` 留下注册残留。

裸 `ak`（无子命令）SHALL 输出与 `ak --help` 等价的完整 help 到 stdout 并以退出码 0 退出，MUST NOT 启动守护进程。帮助信息 SHALL 简洁明了（动词一句话说明，不堆细节）；顶层 help 末尾 SHALL 有 `Examples:` 小节，示例总数 MUST 少于 5 行，覆盖最快上手路径：启动 daemon、`ak run -- <cmd>` 注册散装程序、单程序目标 `<program>`、整组目标 `<app>/all`；示例注释 SHALL 提示指定 app 内程序写 `<app>/<program>`。示例 SHALL 可直接复制执行（仅允许用户需替换的名字占位），MUST NOT 堆叠与上手无关的高级用法。裸 `ak run`（无 `--`/`--cmd`）SHALL 报用法错误并列出 ad-hoc 的两种形态（`run -- <cmd...>` / `run --cmd "<字符串>"`），以退出码 2 退出。

`ak ps|start|stop|restart|apply|log|pid` 为其余控制子命令（通过本地 API 操作守护进程）；`ak daemon shutdown` SHALL 停止全部程序并退出守护进程；`ak compose|remove` 为应用注册子命令（离线直接读写 daemon 配置，在线时经控制 API 同步，见 `app-registry`）。`ak apply` SHALL 支持范围参数（缺省全部 pending / `<program>` / `<app>/<program>` / `<app>/all`）与 `--restart` 开关，输出逐程序的变更与动作结果。`ak remove` SHALL 接受同一目标文法：`remove <program>` 移除散装程序记录，`remove <app>/all` 移除整个 app；app 内程序不支持单独 remove（须改 compose 声明后应用），且 MUST NOT 因单 token 命中应用名而隐式移除 app。顶层 `reload` 动词 SHALL 移除，重载入口迁至 `ak config --reload`（daemon 配置面动作：经既有 `/v1/reload` 端点触发守护进程重读配置并立即重扫，组合规则与退出码见 `configuration`「config 子命令」；控制面 API 零变化）；`ak reload` 调用 SHALL 得到未知子命令错误。

`ak log` SHALL 支持一次查看多个程序：`log <p1> [p2...] [-f] [--tail N] [--stream out|err|both]`。多程序时 SHALL 按 `[name] ` 前缀标识每行归属；单程序时输出 MUST NOT 添加前缀。`--stream both` SHALL 合并双流输出。`-f/--follow` 跟随输出与 `--tail N` 语义保持不变。

`ak ps` SHALL 默认输出人读表格：每程序一行，列与 shell 的 `ps` 表格一致（共享渲染器：NAME、APP、STATE、PID、RESTARTS、UNHEALTHY）并增列配置本体路径与描述，以及 **PENDING** 列——磁盘配置与运行定义存在待应用差异的程序 SHALL 带变更标记（如 changed/new），无差异为空；app 级注册增删（apps_added/apps_removed）、daemon 级 hints 与检出错误 SHALL 以表格尾部的摘要行呈现；unhealthy 程序 SHALL 带标记；散装程序的 APP 列 SHALL 显示 `-`；app 内程序的 APP 列 SHALL 显示所属应用名；描述列取程序说明（`program_desc`，未声明时取 `description`）的首行，超过 60 个显示列 SHALL 截断并以 `…` 结尾，未声明为 `-`；列宽 SHALL 按显示宽度对齐（东亚宽字符计 2 列），表格 MUST NOT 因名称或描述含非 ASCII 字符而错位；`--out json` SHALL 输出与 `GET /v1/status` 等价的 pretty JSON（`--out table` 为缺省；pending 信息投影已含于其中，`--out json` 形态零新增字段）。`--all` SHALL 展示全量视图：除守护进程已加载的程序外，还包含已注册但未运行/未 apply 的 app（由 CLI 本地读注册表与 `/v1` 投影在客户端合并），其程序行同样带 PENDING 标记。守护进程离线时：不带 `--all` 的 `ps` SHALL 输出不可达提示并以退出码 3 退出；`ps --all` SHALL 降级为本地注册表清单（名称——app 行按上述 APP 列规则显示、散装程序行显示程序名，配置本体路径、描述）并注明 daemon offline，以退出码 0 退出。

`appkeeper action <program> <action>` SHALL 执行自定义动作并输出退出码与输出尾部，CLI 退出码 SHALL 透传动作自身的退出码（调用失败为 1，守护不可达为 3）；`appkeeper signal <program> <SIGNAL>` SHALL 投递白名单信号；`pid`/`log`/`action`/`signal` 为进程面动词，SHALL 以全局唯一的程序名无前缀寻址（散装程序的程序名即记录名，分组 app 的程序名独立；帮助文案 SHALL 注明）。`start|stop|restart` SHALL 采用统一目标文法 `<program>` / `<app>/<program>` / `<app>/all`：`<program>` 为单程序，`<app>/<program>` 为指定 app 内的程序，`<app>/all` 为整 app 扇出（服务端按序展开/逆序停止）；第二位置 `<app> <program>` MAY 作为等价旧形式。原 `--app` 旗标 SHALL 移除，`ak start --app x` 类调用得到 clap 未知参数错误。

控制命令 SHALL 使用如下退出码约定：0 成功（含 apply 无变更的幂等情形、裸 `ak` 的 help 输出、`ps --all` 的离线降级清单）；1 一般错误（如非法状态转换、未知程序、注册校验失败）；2 配置错误（含被拦截的守护形态 `run`、无操作数的裸 `run` 用法错误、裸 `ak daemon` 的 usage 错误、命令无法解析）；3 守护进程不可达。

#### Scenario: 守护进程未运行

- **WHEN** 守护进程未启动时执行 `ak ps`
- **THEN** 输出守护进程不可达的提示，退出码为 3

#### Scenario: CLI 停止程序

- **WHEN** 执行 `ak stop <name>` 且该程序正在运行
- **THEN** 命令返回成功，程序进入 `stopped`

#### Scenario: 单 token 按程序启动

- **WHEN** 执行 `ak start api` 且 `api` 是某 app 内的程序名（同时存在名为 `api` 的 app）
- **THEN** 只启动名为 `api` 的程序，MUST NOT 按 app 扇出；若不存在同名程序而只有 app `api`，报未知程序并提示 `api/all`

#### Scenario: app/program 指定程序

- **WHEN** 执行 `ak start gateway/api`（或旧形式 `ak start gateway api`）
- **THEN** 仅启动 app gateway 下的 `api` 程序，二者语义等价

#### Scenario: 保留字 all 不被当作程序

- **WHEN** 执行 `ak start all` 或 `ak stop all`
- **THEN** 以退出码 2 报用法错误，提示整组操作为 `<app>/all`，不启动/停止任何程序

#### Scenario: CLI 跟随日志

- **WHEN** 执行 `ak log <name> -f`
- **THEN** 先输出最近的日志，随后持续输出新增行，直到用户中断

#### Scenario: apply 无变更幂等退出

- **WHEN** 配置无 pending 时执行 `ak apply`
- **THEN** 输出「无变更」提示，退出码 0，无程序受影响

#### Scenario: CLI 执行动作并透传退出码

- **WHEN** 执行 `appkeeper action api upgrade` 且动作命令以退出码 3 结束
- **THEN** stdout 展示动作的输出尾部，CLI 以退出码 3 退出

#### Scenario: CLI 发送信号

- **WHEN** 执行 `appkeeper signal web USR1`，随后执行 `appkeeper signal web KILL`
- **THEN** 前者投递成功退出码 0；后者报错（不在白名单）退出码 1

#### Scenario: run 启动已注册程序

> 本变更将启动形态移至 `start`（标题为既有场景锚点，现行行为以下文为准）。

- **WHEN** 执行 `ak start web` 且 `web` 为已注册的已停止程序
- **THEN** 请求经控制面 API 下发，程序进入运行状态，输出含程序名、配置路径与 PID；退出码 0

#### Scenario: CLI 扇出启动

> 标题为既有场景锚点；整 app 扇出现以 `<app>/all` 表达。

- **WHEN** 执行 `ak start gateway/all`
- **THEN** 服务端按排序规则逐程序启动，输出逐程序结果；未知 app 报错退出码 1

#### Scenario: run 扇出启动整个 app

> 本变更将扇出形态表示为 `start <app>/all`（标题为既有场景锚点，现行行为以下文为准）。

- **WHEN** 执行 `ak start demo/all` 且 demo 的全部程序成功拉起
- **THEN** 输出逐程序一行（程序名、配置路径、PID、状态），全部成功时退出码 0；任一失败时非零退出并列出失败项

#### Scenario: run --json 机器可读

> `--json` 由 `start` 与 ad-hoc `run` 共同支持（标题为既有场景锚点，现行行为以下文为准）。

- **WHEN** 执行 `ak start demo/all --json`
- **THEN** stdout 输出等价结构的 JSON（含每程序 name/config/pid/status），可被脚本解析

#### Scenario: run 阻塞至守护进程返回

- **WHEN** 执行 `ak start web`（或 `ak run --name web -- ./server`）且程序需要数秒才判定启动成功
- **THEN** 命令持续等待，直到收到守护进程的最终结果才打印并退出，MUST NOT 在结果返回前退出

#### Scenario: run 离线退出 3 且不拉起

- **WHEN** 守护进程未运行时执行 `ak start web` 或 `ak run --name web -- ./server`
- **THEN** 输出守护进程不可达提示，退出码 3，MUST NOT 后台拉起守护进程，`app_dir` 不变

#### Scenario: run 失败不污染注册目录

- **WHEN** 执行 `ak run --name bad -- /nonexistent/binary` 且守护进程在线
- **THEN** stderr 明确展示启动失败原因，以非零码退出，`app_dir` 中不出现 `bad.toml` 或任何占位残留

#### Scenario: start 动词已移除

> 历史锚点：`start` 曾被移除并改用 `run` 启动；本变更起 `start` 为正式启动动词（与 `stop` 对偶），拦截器已删除。

- **WHEN** 执行 `ak start web` 且 `web` 为已注册的已停止程序
- **THEN** 程序经控制面启动成功，退出码 0（不再报「已移除」错误）

#### Scenario: 裸 ak 输出 help

- **WHEN** 执行 `ak`（不带任何子命令与参数）
- **THEN** 完整 help 输出到 stdout（与 `ak --help` 等价，含子命令列表），每个动词一句话说明；末尾 `Examples:` 小节少于 5 行，覆盖 `ak daemon start`、`ak run -- <cmd>`、`ak start <program>` 与 `ak stop <app>/all`，并提示指定 app 内程序写 `<app>/<program>`；退出码 0，不启动守护进程

#### Scenario: help 示例覆盖目标文法

- **WHEN** 执行 `ak --help`
- **THEN** 示例行数少于 5，`<program>`、`<app>/<program>`、`<app>/all` 三种写法均被展示；示例不含已移除的 `--app`，也不把裸应用名示例为整组操作

#### Scenario: daemon 前台守护

- **WHEN** 执行 `ak daemon start --foreground`
- **THEN** 守护进程前台运行（与本变更之前裸 `ak run` 的行为一致），Ctrl+C 优雅停机

#### Scenario: 守护形态 run 被拦截并提示

- **WHEN** 执行 `ak run --detach`
- **THEN** 以退出码 2 失败，错误信息提示改用 `ak daemon start`，不启动任何守护进程

#### Scenario: 仅带 config 的守护形态 run 提示 unit 重新生成

- **WHEN** 执行 `ak run --config /etc/appkeeper/daemon.toml`（无其他操作数，systemd 旧 ExecStart 形态）
- **THEN** 以退出码 2 失败，错误信息提示改用 `ak daemon start --foreground`，并提示既有 systemd unit 须以 `ak daemon install --force --now` 重新生成

#### Scenario: 无操作数的裸 run 报用法错误

> 本变更后 `run` 仅剩 ad-hoc 两形态（标题为既有场景锚点，现行行为以下文为准）。

- **WHEN** 执行 `ak run`（无 `--`、无 `--cmd`）
- **THEN** 以退出码 2 失败，错误信息列出 ad-hoc 的两种形态（`run -- <cmd...>` / `run --cmd "<字符串>"`）

#### Scenario: run 的 ad-hoc 命名参数为 --app

> 标题为既有场景锚点；现行命名参数为 `--name`（`--app` 与 `--id` 均已移除），且只创建散装程序。

- **WHEN** 执行 `ak run --name web -- python -m http.server 8000`
- **THEN** 注册为散装程序 `web`（投影中 `standalone: true`、`app` 为空）；`--app` 不再是合法参数（clap 报未知参数，退出码 2）

#### Scenario: run 的 ad-hoc 复合名指定 app 与程序

> 标题为既有场景锚点；`run` 不再支持 `app/program` 复合名。

- **WHEN** 执行 `ak run --name gateway/api -- ./api`
- **THEN** 以退出码 2 拒绝（非法程序名），提示 `--name` 只接受单个程序名；不写盘、不启动进程

#### Scenario: status 默认输出人读表格

- **WHEN** 执行 `ak ps` 且守护进程在线、存在运行中与已停止的程序
- **THEN** 输出每程序一行的表格，列与 shell 的 `ps` 表格一致（NAME/APP/STATE/PID/RESTARTS/UNHEALTHY）并含配置本体路径与描述，不健康程序带标记；散装程序的 APP 列为 `-`；无 JSON 大括号输出

#### Scenario: status --json 保留机器可读输出

- **WHEN** 执行 `ak ps --out json`
- **THEN** 输出与本变更之前默认输出等价的 pretty JSON（守护进程信息 + 程序状态投影），供脚本消费

#### Scenario: ps 直显待应用变更

- **WHEN** 修改某运行中程序的磁盘配置并等待一个重扫周期后执行 `ak ps`
- **THEN** 该程序行的 PENDING 列带变更标记（changed），其余程序为空；app 级注册增删以表格尾部摘要行呈现；执行 `ak apply` 后标记消失

#### Scenario: log 多程序聚合跟随

- **WHEN** 执行 `ak log web api -f` 且两个程序均有新增输出
- **THEN** 两个程序的行交错输出，每行以 `[web] `/`[api] ` 前缀标识归属，直到用户中断

#### Scenario: log 单程序不加前缀

- **WHEN** 执行 `ak log web --tail 50`
- **THEN** 输出最近 50 行且不带任何前缀，与本变更之前的输出一致

#### Scenario: log 合并双流

- **WHEN** 执行 `ak log web --stream both --tail 20`
- **THEN** out 与 err 两个流的最近行均被输出（跟随形态下实时交错）

#### Scenario: 未知程序报错

- **WHEN** 执行 `ak start nosuch`
- **THEN** 返回 404 的控制面错误信息并以退出码 1 退出

#### Scenario: 旧动词已移除

- **WHEN** 执行 `ak status`、`ak list`、`ak shutdown`、`ak add`、`ak service ...` 或 `ak reload`
- **THEN** 报未知子命令错误（无迁移提示、无别名），退出非零

#### Scenario: 裸 daemon 报 usage 错误

- **WHEN** 执行 `ak daemon`（无子命令）
- **THEN** 以退出码 2 报 usage 错误并列出四个子命令，不启动守护进程

#### Scenario: daemon shutdown 停机

- **WHEN** 守护进程在线时执行 `ak daemon shutdown`
- **THEN** 全部程序被优雅停止后守护进程退出，命令以 0 退出；守护进程离线时以退出码 3 报不可达

#### Scenario: ps --all 全量视图

- **WHEN** 守护进程在线时执行 `ak ps --all`，存在已注册但未 apply（pending）的 app
- **THEN** 表格同时包含已加载程序与已注册未运行的 app（标注其未运行/未 apply 状态），退出码 0

#### Scenario: ps --all 离线降级

- **WHEN** 守护进程未运行时执行 `ak ps --all`
- **THEN** 输出注明 daemon offline 的本地注册表清单（名称、配置本体路径、描述），退出码 0

#### Scenario: ps 的 APP 列显示显示名与 id

> 标题为既有场景锚点；APP 列现行只显示应用名。

- **WHEN** app `shop-web` 声明 `[app] desc = "面向顾客的 Web 前端"`，其程序 `api` 另写 `[program.api] desc = "订单接口"`，另有程序表写 `desc = "本机采集代理"` 的散装程序 `agent`，执行 `ak ps`
- **THEN** APP 列只显示应用名（`shop-web`，散装程序为 `-`）；`api` 行的描述列为「订单接口」，`shop-web` 其余程序行为 desc 首行（超宽截断），`agent` 行为其 `desc`；含中文的行与相邻行列边界对齐

#### Scenario: shell 的 ps 与离线清单同一规则

- **WHEN** 在 shell 中输入 `ps`，或在守护进程离线时执行 `ak ps --all`
- **THEN** APP 列 / 名称列只显示应用名与程序名，描述同样取首行并截断

#### Scenario: run 的 --name 已改名为 --id

> 标题为既有场景锚点；`--id` 已移除，现行命名参数为 `--name`。

- **WHEN** 执行 `ak run --id web -- python -m http.server 8000`
- **THEN** 以退出码 2 报未知参数并提示 `--name`，不写盘、不启动进程

### Requirement: shell 子命令

单二进制 SHALL 另提供客户端入口 `appkeeper shell`：交互式 REPL（详见
`shell-client` 能力规范），经控制面 API 与根进程通信，`-e "<命令>"` 进入单命令
模式。SHALL 遵循既有退出码约定：0 成功；1 一般错误；2 配置错误；3 守护进程
不可达。（原 `appkeeper system webui` 随 webui 子命令一并移除，控制台改为
daemon 配置驱动，见 webui-api 能力规范。）

#### Scenario: shell 纳入退出码约定

- **WHEN** 守护进程未启动时执行 `appkeeper shell -e "ps"`
- **THEN** 输出守护进程不可达提示，退出码为 3

### Requirement: 注册并启动端点

守护进程 SHALL 提供「注册并启动」端点（ad-hoc `run` 的服务端实现），接受一个临时程序定义（命令、参数、环境变量、工作目录、可选 `--name`、`force`、restart/backoff 等微调 flag，以及可选的说明——来自 `--desc`，写入该程序表的 `desc`）。名称 SHALL 为单个可选**程序名**，语法与解析规则见 `app-registry` 的「run ad-hoc 散装程序注册与命名」；端点 SHALL **只创建散装程序记录**，MUST NOT 接受 app 归属或 `app/program` 复合名。端点 SHALL 按以下顺序处理：

1. 解析名称：显式 `name` 直接作为程序名；未提交名称时按命令 stem 解析出唯一名字（基名占用时顺延 `<stem>-<N>`）；把最终程序名回传客户端。语法错误（空值、含 `/`、非法字符、保留字 `all`）SHALL 以校验错误回传；
2. 校验定义：命令可解析为绝对路径；显式名称对应的记录已存在（任一分区）、内存中已有同名 app 或程序、或该名字已被任何 app 占用时，SHALL 回传 409 冲突；缺省名解析已避开占用，不因重名回传冲突；程序名全局唯一仍是硬校验；
3. 启动该程序并等待判定「启动成功」——进程存活超过 `startsecs`，且该程序若配置了健康探测，则其首轮探测通过。`force` 且新旧配置逐字节相同的情况下 SHALL 跳过本步，不启动任何进程；
4. 判定成功后，将定义写入 `app_dir/adhoc/<程序名>.toml` 完成注册（落盘契约见 `app-registry` 能力规范）。`force` 且配置有差异时，记录在启动判定前即原子落盘；配置无差异时不写盘。

名称解析与同名判定 SHALL 在守护进程的命令处理路径中完成（注册表记录、内存中的同名 app/程序、暂存 app 同源判定），MUST NOT 仅由客户端预检，以免与巡检/apply 竞态后仍覆盖既有应用或产生重名。名称解析 MUST NOT 启动进程或写盘；暂存残留的判定 SHALL 先于顺延（候选名对应未落盘的暂存 app 时回传残留态）。散装程序不属于任何 app，端点在注册记录中 MUST NOT 写入 app 归属（默认不写 `[app]` 表）；`--desc` 仅作为元数据写入只含 `desc` 的 `[app]` 表，不构成 app 身份。端点请求体的字段名不随 CLI 旗标改名而变化。

任一步骤失败时，守护进程 SHALL 回传结构化错误（失败阶段 + 可读原因），且 MUST NOT 在 `app_dir` 留下注册文件或占位残留；已启动但判定失败的进程 SHALL 被停止并清理。**显式名称**的同名冲突 SHALL 以 409 状态冲突回传，且 MUST NOT 写盘、MUST NOT 启动新进程、MUST NOT 停止或重启既有进程。

端点 SHALL 回传成功结果，含 `{程序名, 配置路径, PID, 是否散装}`：程序名即散装记录名；对扇出（app 级）请求 SHALL 回传逐程序结果数组。缺省名发生顺延时，成功结果 SHALL 额外标记 `auto_named: true`（未顺延时为 `false` 或省略）。

#### Scenario: 成功注册并启动

- **WHEN** 客户端提交合法定义且程序在 `startsecs` 内稳定运行（无健康探测）
- **THEN** 守护进程启动程序、判定成功、写入 `app_dir/adhoc/<name>.toml`（不含 `[app]`），回传程序名、配置路径与 PID

#### Scenario: 缺省名被占用时自动顺延成功

- **WHEN** 客户端提交的命令 stem 对应的名字已被注册，且请求未带名称、未带 `force`
- **THEN** 守护进程以 `<stem>-<N>` 注册并启动，回传该名字、配置路径、PID 与 `auto_named: true`，既有同名应用不受影响

#### Scenario: 显式分组名注册

> 标题为既有场景锚点；注册端点不再接受 `app/program` 复合名。

- **WHEN** 客户端提交 `name = "gateway/api"`
- **THEN** 以校验错误回传（程序名不得含 `/`），不写盘、不启动进程

#### Scenario: 显式名称同名仍回传冲突

- **WHEN** 客户端显式提交已注册的应用名（或已被任何应用占用的程序名）且未带 `force`
- **THEN** 守护进程以 409 状态冲突错误回传，不写盘、不启动新进程、不停止或重启既有进程，MUST NOT 自动改名为 `<name>-N`

#### Scenario: 启动失败不留残留

- **WHEN** 客户端提交的命令在 `startsecs` 内退出（或 `startretries` 耗尽进入 `fatal`）
- **THEN** 守护进程回传启动失败的结构化错误，`app_dir` 中不出现该注册文件与占位残留

#### Scenario: 名称冲突被拒绝

- **WHEN** 提交的定义其**显式**程序名与**其他应用**的已注册程序冲突
- **THEN** 守护进程以 409 状态冲突回传，不启动任何进程、不写盘，MUST NOT 自动加后缀

#### Scenario: 同名重复提交走再生

> 标题为既有场景锚点，现行行为以下文为准：显式名称未带 `force` 时同名重复提交被拒绝；带 `force` 时按差异覆盖、无差异空操作。缺省名称不适用本场景，走自动顺延。

- **WHEN** 对已注册的同名散装程序（无论其程序当前是否在运行）再次提交**显式**定义且未带 `force`
- **THEN** 守护进程以 409 状态冲突错误回传，不写盘、不启动新进程、不停止或重启既有进程，MUST NOT 以「幂等成功」放行

#### Scenario: force 且配置有差异

- **WHEN** 对已注册的同名散装程序提交带 `force` 且渲染结果与磁盘记录不同的定义
- **THEN** 守护进程原子重写记录，停止旧程序并按新定义启动，回传新 PID

#### Scenario: force 且配置无差异

- **WHEN** 对已注册的同名散装程序提交带 `force` 且渲染结果与磁盘记录逐字节相同的定义
- **THEN** 守护进程不写盘、不停止/重启进程、不启动新进程，回传成功结果并标记 `unchanged`

#### Scenario: 保留字 all 被拒绝

- **WHEN** 提交的定义程序名为 `all`（显式指定，或由命令 stem 推导）
- **THEN** 守护进程以校验错误回传，不启动进程、不写盘

### Requirement: 启动进度流式反馈

「注册并启动」端点 SHALL 在程序配置了健康探测时向客户端流式回传进度：至少包含开始阶段（含预估等待上限）与最终结果帧；无健康探测时 SHALL 直接回传最终结果，无需中间帧。进度信息 SHALL 至少说明当前所处阶段（spawn 后等待 `startsecs` / 等待健康探测）与预估等待上限，使客户端可据此向用户展示等待进度。

客户端 SHALL 逐行打印进度，使用户在等待期间看到进展；最终结果 SHALL 以成功或失败的形式呈现，失败时完整展示错误原因。

#### Scenario: 有健康探测时流式反馈

- **WHEN** 提交的定义其程序配置了健康探测，且启动判定需要等待
- **THEN** 守护进程流式回传含预估等待上限与阶段信息的进度帧，最终回传成功或失败结果；客户端逐行打印这些进度

#### Scenario: 无健康探测直接返回结果

- **WHEN** 提交的定义其程序未配置健康探测
- **THEN** 端点回传最终结果（成功含 PID 或失败原因），不产生中间进度帧

### Requirement: API 准入控制

控制端点的准入 SHALL 由端点形态唯一决定，两种形态的准入机制 SHALL NOT 混合：

**本地 IPC 形态（缺省）**：请求的准入 SHALL 完全由操作系统依据端点属主判定：unix 上控制 socket 的权限位 SHALL 为 `0600`、其所在 uid 目录 SHALL 为 `0700`，Windows 上控制管道的 DACL SHALL 仅允许守护进程运行账户、SYSTEM 与 Administrators，并显式移除 Everyone / Users / Authenticated Users。此形态下控制面 SHALL NOT 使用应用层凭据：`[daemon] auth_token` MUST NOT 被设置（配置组合校验拒绝），服务端 SHALL 忽略请求携带的任何 `Authorization` 头。非属主用户 SHALL 在 `connect()` 阶段即被内核拒绝，SHALL NOT 收到任何 API 响应，程序状态与日志 MUST NOT 被泄露。

**TCP 形态**：属主模型不适用（TCP 无内核层身份），准入 SHALL 由 `[daemon] auth_token` 承担：除 `/v1/health` 外的所有请求 SHALL 要求 `Authorization: Bearer <token>`，缺失或不匹配 SHALL 返回 401 且不泄露程序状态；`/v1/health` SHALL 免凭据（其响应 MUST NOT 包含任何程序信息，仅存活信号）。`auth_token` 为空的 `tcp://` 配置 SHALL 在启动期被组合校验拒绝（见 `configuration`），MUST NOT 存在「TCP 无 token」的可运行状态。

#### Scenario: 非属主用户无法连接

- **WHEN** 以非守护进程运行账户的用户尝试连接本地 IPC 控制端点
- **THEN** 连接在内核层被拒绝（权限错误），无任何 API 响应返回，程序状态不被泄露

#### Scenario: 属主用户正常连接

- **WHEN** 以守护进程运行账户的用户请求 `/v1/status`
- **THEN** 正常返回 200 响应；响应中不包含任何鉴权相关字段

#### Scenario: 携带旧 token 头不受影响

- **WHEN** 请求携带任意 `Authorization` 头的 `/v1/status`，且调用者为端点属主
- **THEN** 返回 200；服务端不读取、不校验、不记录该头

#### Scenario: TCP 形态拒绝匿名请求

- **WHEN** 配置 `socket = "tcp://..."` 且 `auth_token` 已设置，请求未携带正确凭据的 `/v1/status`
- **THEN** 返回 401，程序状态不被泄露

#### Scenario: TCP 形态放行正确凭据

- **WHEN** 请求携带正确的 Bearer token 的 `/v1/status`
- **THEN** 正常返回 200 响应

#### Scenario: TCP 形态健康探测免凭据

- **WHEN** 未携带凭据请求 TCP 形态的 `/v1/health`
- **THEN** 返回 200 与存活信号；响应不包含任何程序状态

#### Scenario: TCP 无 token 不可启动

- **WHEN** 配置 `socket = "tcp://127.0.0.1:7310"` 但未配置 `auth_token`，执行 `ak validate` 或 `ak daemon start`
- **THEN** 校验失败并说明 tcp:// 形态必须配置 auth_token，守护进程不启动

### Requirement: 控制 socket 端点

守护进程 SHALL 通过 `[daemon] socket` 配置的单一控制端点对外服务。该值 SHALL 为 URL 形态自识别的字符串：`tcp://host:port` 前缀声明 TCP 形态（host 与端口 SHALL 可解析，端口 1–65535），其它非空值 SHALL 视为本地 IPC 路径。缺省值为 `/run/appkeeper/<uid>/ak.sock`（unix）与 `\\.\pipe\<用户名>.sock`（Windows），两者均把当前 uid / 用户名纳入路径以支持同机多用户并存。unix 上 `/run/appkeeper` 父目录 SHALL 为 `0755`、其下 uid 子目录 SHALL 为 `0700`，守护进程 SHALL 在缺失时创建这些目录。空值 SHALL 被校验拒绝；`tcp://` 值无法解析 SHALL 被校验拒绝。

客户端 SHALL 从同一配置解析端点形态并拨号，TCP 形态 SHALL 自动附带 `auth_token` 凭据。`ak shell`、`ak run` 及全部控制子命令、后台拉起协议的就绪探测、基准测量工具 SHALL 全部经同一端点通信，MUST NOT 存在绕过该端点的第二条控制面路径。

#### Scenario: 默认路径含 uid 分层

- **WHEN** 未配置 `[daemon] socket`，守护进程以 uid 1000 启动
- **THEN** 控制端点为 `/run/appkeeper/1000/ak.sock`，其所在目录权限为 `0700`

#### Scenario: 同机多用户并存

- **WHEN** root 用户与 uid 1000 用户各自运行一个守护进程实例
- **THEN** 两者使用各自的端点，互不冲突；任一方的客户端无法连接另一方的端点

#### Scenario: 自定义 socket 路径

- **WHEN** 配置 `[daemon] socket = "/tmp/ak-test.sock"` 后启动守护进程
- **THEN** 控制端点创建于该路径，客户端从同一配置解析并成功通信

#### Scenario: TCP 形态启动

- **WHEN** 配置 `[daemon] socket = "tcp://127.0.0.1:7310"` 与 `auth_token` 后启动守护进程
- **THEN** 守护进程监听该 TCP 端点且不创建任何 socket 文件；客户端从同一配置拨号通信

#### Scenario: 非法 socket 值被拒绝

- **WHEN** 配置 `[daemon] socket = ""`（空值）或 `socket = "tcp://127.0.0.1"`（缺端口）或 `socket = "tcp://127.0.0.1:99999"`（端口越界）
- **THEN** 校验失败并拒绝以该配置启动，错误信息指明形态与解析失败原因

#### Scenario: 远程管理即配置

- **WHEN** 另一台机器的配置文件写 `socket = "tcp://<host>:7310"` 与对应 `auth_token`，执行 `ak -c <该配置> ps`
- **THEN** CLI 经 TCP 端点操作远端守护进程；无需任何额外机制

### Requirement: 启动冲突与陈旧端点处理

守护进程启动时若控制端点路径已被占用，SHALL 先尝试连接该端点以判定占用性质：连接成功说明已有实例在运行，SHALL 以明确的错误信息退出（非零码）并提示可能已有实例在运行；连接被拒（无监听者）说明是上次异常退出留下的陈旧端点，SHALL 删除该端点后重建并正常启动。删除前 SHALL 校验该路径确为 socket/管道端点而非任意文件，MUST NOT 删除非端点路径。同机重复启动 SHALL NOT 静默成功。

#### Scenario: 已有实例占用时拒绝启动

- **WHEN** 第二个守护进程实例以相同配置启动，且能连接到既有端点
- **THEN** 启动失败，错误信息指出已有实例正在运行，且既有实例的端点未被删除

#### Scenario: 陈旧端点被清理后正常启动

- **WHEN** 控制 socket 路径存在但连接被拒（上次进程崩溃残留）
- **THEN** 守护进程删除该陈旧端点并重新绑定，正常启动；既有程序不受影响

#### Scenario: 非端点路径不被删除

- **WHEN** 目标路径存在但不是 socket/管道端点
- **THEN** 启动失败并明确报告该路径被非端点文件占用，MUST NOT 删除该文件

### Requirement: 控制面连接失败的错误区分

客户端连接控制端点失败时 SHALL 区分失败原因并给出对应提示，退出码均为 3：

- **端点不存在**（守护进程未运行）报「守护进程不可达」，与既有约定一致；
- **本地 IPC 端点存在但当前用户无权连接**（权限错误）SHALL 指明端点属主与当前用户不一致并提示需要更高权限，而不是笼统的「不可达」；
- **TCP 形态凭据被拒**（HTTP 401）SHALL 作为业务答案透传（既有 401 处理路径），提示中说明 `tcp://` 形态需要 `[daemon] auth_token`。

#### Scenario: 守护进程未运行时不可达

- **WHEN** 守护进程未启动时执行 `ak ps`
- **THEN** 输出守护进程不可达的提示，退出码为 3

#### Scenario: 权限不足的专属提示

- **WHEN** 守护进程以 uid 0 运行，而当前用户为 uid 1000，执行 `ak ps`
- **THEN** 退出码为 3，错误信息指出控制端点属主为 uid 0、当前用户为 uid 1000，并提示需要更高权限；MUST NOT 表述为守护进程未运行

#### Scenario: TCP 凭据错误的专属提示

- **WHEN** 配置指向 `tcp://` 端点且 `auth_token` 与守护进程不一致，执行 `ak ps`
- **THEN** 退出码为 3，错误信息包含 401 与「tcp:// 形态需要 auth_token」的提示；MUST NOT 表述为守护进程未运行

### Requirement: App 移除控制端点

控制面 SHALL 提供两个移除端点：`POST /v1/programs/<name>/remove` 只移除散装程序记录，`POST /v1/apps/<app>/remove` 移除整个 compose app。两者 SHALL 经守护进程的命令队列执行 app-registry 定义的无存活进程前置检查、注册删除与状态清理，MUST NOT 由客户端或 HTTP 连接线程自行停止进程或维护注册文件。

散装程序的移除 SHALL 只走程序面端点；app 内程序不提供单独移除（其归属由 compose 声明决定），对 app 内程序请求 `POST /v1/programs/<name>/remove` SHALL 返回 400 并提示修改 compose 声明后应用。app 级端点 MUST NOT 接受散装程序名：散装程序不是 app，请求 `/v1/apps/<name>/remove` 且该名字只对应散装记录时 SHALL 返回 404（或结构化提示改用程序面端点）。

未知 app 或散装程序 SHALL 返回 404；目标 app 中任一程序处于 `running`、`starting`、`stopping` 或 `backoff` 时 SHALL 返回 409，响应列出阻塞程序及状态；成功 SHALL 返回结构化结果，至少含 app 名（散装程序即程序名）、注册记录路径、是否删除生成文件及保留的外部配置路径（适用时），结果 SHALL 表明移除已生效且无需 apply。端点在本地 IPC 与 TCP 形态下的准入规则和响应语义 SHALL 一致。

`ak remove <target>` SHALL 调用对应端点：`remove <program>` 移除散装程序记录（请求 `POST /v1/programs/<program>/remove`），`remove <app>/all` 移除整个 app（请求 `POST /v1/apps/<app>/remove`）；单 token 只命中 app 名时 MUST NOT 隐式移除 app，应报未知程序并提示 `<app>/all`。app 内程序不支持单独 remove（其归属由 compose 声明决定），非 `<app>/all` 的 app 内程序目标 SHALL 以用法错误拒绝并提示改 compose 声明。守护不可达时输出提示并以退出码 3 退出；CLI MUST NOT 隐式拉起守护进程，也不得在请求后另行触发 reload 或 apply。其他控制错误的退出码保持 CLI 既有约定。

#### Scenario: 存活程序导致移除冲突

- **WHEN** 对含 running 程序的 web 请求 `POST /v1/apps/web/remove`
- **THEN** 返回 409，错误列出阻塞程序及状态；web 的状态与注册记录不变，其他程序也未被停止

#### Scenario: 已停止应用立即移除

- **WHEN** 对全部程序已停止的 web 请求 `POST /v1/apps/web/remove`
- **THEN** 返回包含 app 与配置路径的结构化成功结果，后续状态投影不再含 web，注册记录已删除且没有该 app 的注销 pending

#### Scenario: 未知应用返回 404

- **WHEN** 请求 `POST /v1/apps/not-registered/remove`
- **THEN** 返回 404，注册表与运行状态不变

#### Scenario: CLI 离线不移除

- **WHEN** 守护进程不可达时执行 `ak remove web`
- **THEN** CLI 输出不可达提示并以退出码 3 退出，不直接删除注册、不自动拉起守护进程，也不请求 apply

#### Scenario: 散装程序单名移除

- **WHEN** 对已停止的散装程序 `agent` 执行 `ak remove agent`
- **THEN** 请求 `POST /v1/programs/agent/remove`，端点删除 `app_dir/adhoc/agent.toml`，返回表明无需 apply 的成功结果

#### Scenario: 整 app 移除用 app/all

- **WHEN** 执行 `ak remove gateway/all` 且 gateway 全部程序已停止
- **THEN** 请求 `POST /v1/apps/gateway/remove` 并移除整个 app；而 `ak remove gateway` 只按程序名解析，不存在同名程序时报错并提示 `gateway/all`

#### Scenario: app 内程序不能单独 remove

- **WHEN** 执行 `ak remove gateway/api`（或旧形式 `ak remove gateway api`）
- **THEN** 以用法错误拒绝，提示修改 compose 声明后应用，MUST NOT 删除 app 内单个程序或整个 app

#### Scenario: 程序移除端点拒绝 app 内程序

- **WHEN** 对属于 app gateway 的程序 `api` 请求 `POST /v1/programs/api/remove`
- **THEN** 返回 400 并提示修改 compose 声明后应用，注册记录与运行状态不变

### Requirement: compose up 端点族

守护进程 SHALL 为 `ak compose up` 提供两段式端点（声明文件语义与撞名分支见 `app-registry` 的「声明式编排（compose up）」）：

- `POST /v1/compose/up/preview`：**无副作用**预览。请求 SHALL 携带声明文件内容与渲染基准目录（基准目录用于把相对路径绝对化），MUST NOT 只传文件路径——TCP 形态下 CLI 与守护进程可不在同一台机器；另携带请求的应用名，以及 `-e/--env` 传入的变量名值对（缺省为空对象）。渲染前 SHALL 按 `app-registry` 的替换规则把变量值代入声明文本（替换发生在解析之前，所有字段同源生效）。守护进程 SHALL 解析、校验并渲染，与现有注册记录比对后回传**分类**与详情：
  - `fresh`：无同名记录，可直接提交；
  - `identical`：渲染结果与注册记录逐字节相同，附各程序当前运行态（供 CLI 呈现 ensure-running 结果）；
  - `needs-update`：同名 compose 记录（顶层）与渲染结果有差异，附差异摘要与既有程序运行态；
  - `adhoc-takeover`：同名记录位于 `app_dir/adhoc/`（run 产物），附其运行态；
  - `external-refused`：同名记录为外部部署链接，附 `ak remove` 指引。
  校验失败（非法名/保留字、声明的 `[app] name` 与请求的应用名不一致、解析失败、程序名跨 app 冲突、依赖成环）SHALL 以校验类错误回传，零副作用。程序运行身份解析失败（账号或组不存在、非法 `umask`、Windows 声明 `user`/`group`/`umask`）或身份不可行（守护进程非 root 却要求切换用户或主组）SHALL 同样以校验类错误回传，零副作用，MUST NOT 先落盘或先启动再失败。预览响应 SHALL 携带非致命警告列表（可为空），至少覆盖「程序以 root 身份运行」这一情形；CLI SHALL 将其输出到 stderr，且警告不影响退出码。
- `POST /v1/compose/up`：执行。请求携带同样的声明内容、应用名、`-e/--env` 变量值对与 `force` 布尔。同名判定 SHALL 在守护进程命令处理路径完成，MUST NOT 仅由客户端预检决定（与「注册并启动端点」同源要求，防与巡检/apply 竞态）。分类为 `needs-update` 或 `adhoc-takeover` 而未带 `force` 时 SHALL 以状态冲突类错误回传并附预览详情（供非交互客户端呈现指引），MUST NOT 写盘、MUST NOT 启停任何进程；`external-refused` 无论 `force` 一律以校验/冲突类错误拒绝回传。

执行 SHALL 复用「注册并启动端点」的 staged 契约并扩展到多程序：按 priority 与 depends_on 拓扑拉起、逐个等待启动判定、**全部通过才落盘**；任一失败 SHALL 由服务端自行中止——停止本轮已拉起的程序、清理全部占位残留——并以结构化错误（失败阶段、程序名、原因）回传。进度 SHALL 按「启动进度流式反馈」语义流式回传（逐程序事件帧）。

`identical` 提交 SHALL 为无写盘操作：未运行的程序按守护启动规则拉起（ensure-running）；全部按策略在运行时回传 `unchanged` 成功。`fresh` 提交即完整注册并启动。`needs-update`/`adhoc-takeover` 带 `force` 的提交：停止同名 app 既有程序（收编分支先删除 `adhoc/` 记录）→ 原子落盘新记录 → 按声明拉起。

#### Scenario: 预览返回 fresh

- **WHEN** 客户端对未注册名提交声明内容至 `/v1/compose/up/preview`
- **THEN** 回传 `fresh` 分类与渲染出的程序清单，无任何写盘或进程变化

#### Scenario: 预览返回 needs-update 附差异摘要

- **WHEN** 同名顶层记录与渲染结果有差异时请求预览
- **THEN** 回传 `needs-update`、逐程序差异摘要与既有程序运行态，零副作用

#### Scenario: 预览返回 external-refused

- **WHEN** 同名记录为外部部署链接时请求预览
- **THEN** 回传 `external-refused` 与 `ak remove` 指引，零副作用

#### Scenario: 需交互分类未带 force 被拒绝

- **WHEN** 分类为 `needs-update` 或 `adhoc-takeover` 的提交未携带 `force`
- **THEN** 以状态冲突类错误回传并附预览详情，不写盘、不启停进程

#### Scenario: force 更新停旧写新拉起

- **WHEN** 对 `needs-update` 提交携带 `force=true`
- **THEN** 既有程序被停止、注册记录被原子重写、新声明按序拉起并逐程序回传结果

#### Scenario: 收编删除 adhoc 记录

- **WHEN** 对 `adhoc-takeover` 提交携带 `force=true`
- **THEN** 该程序被停止、`app_dir/adhoc/<name>.toml` 被删除、新记录落盘顶层并按声明拉起

#### Scenario: identical 提交无操作或补拉起

- **WHEN** 对 `identical` 提交且部分程序未运行（无用户停止记录）
- **THEN** 未运行的程序被拉起、注册记录不被改写；全部在运行时回传 `unchanged` 成功

#### Scenario: 启动失败服务端中止

- **WHEN** 提交后某程序未通过启动判定
- **THEN** 本轮已拉起的程序被停止、无注册文件与占位残留，回传含失败阶段与程序名的结构化错误

#### Scenario: 逐程序流式进度

- **WHEN** 多程序声明提交执行
- **THEN** 守护进程按启动顺序流式回传逐程序进度帧（启动判定通过/失败），最终回传整体结果

#### Scenario: 远程客户端按内容提交

- **WHEN** TCP 形态控制端点下，CLI 从另一台机器提交声明内容与基准目录
- **THEN** 渲染与注册成功，全程不依赖守护进程侧存在 `appkeeper.toml` 文件路径

#### Scenario: 预览携带非致命警告

- **WHEN** 声明未指定 `user` 且守护进程以 root 运行，客户端请求预览
- **THEN** 响应含「程序将以 root 身份运行」的警告项，CLI 打印到 stderr，分类仍为正常分类且退出码不受影响

#### Scenario: 身份不可行时预检拒绝

- **WHEN** 守护进程以非 root 运行，声明要求 `user = "deploy"`
- **THEN** 预览与提交均返回校验类错误并说明原因，不写盘、不启动任何进程

#### Scenario: 未知账号在解析期被拒绝

- **WHEN** 声明中的 `user` 指向不存在的账号
- **THEN** 预览返回校验类错误，零副作用

#### Scenario: 声明 id 与请求名不一致

> 标题为既有场景锚点；现行声明的键为 `name`。
- **WHEN** 声明写 `[app] name = "shop-web"`，客户端以应用名 `shop` 提交声明内容至 `/v1/compose/up/preview`
- **THEN** 以校验类错误回传并指明声明值 `shop-web` 与请求值 `shop`；不写盘、不停启任何进程

#### Scenario: compose up 的 --id 已移除

- **WHEN** 执行 `ak compose up --id shop`
- **THEN** CLI 以退出码 2 报未知参数并提示 `--name`，不向守护进程发送请求

### Requirement: 服务托管时的停机命令语义

当守护进程由系统服务管理器托管（见 `service-registration` 的「服务托管识别」）时：

- `POST /v1/shutdown` SHALL 返回 409，MUST NOT 停止任何程序、MUST NOT 让守护进程退出；响应 SHALL 说明守护进程由服务管理器托管，并给出对应的停机命令（Linux `systemctl stop <unit>`，Windows `sc stop <name>` 或服务管理器）。
- `ak daemon shutdown` SHALL 以非零退出码呈现该拒绝与提示，且 MUST NOT 产生副作用。

Linux 的 `<unit>` SHALL 取自守护进程自身的 cgroup 归属（`/proc/self/cgroup` 中的 unit 名）；无法判定时 SHALL 以「当前 unit」表述并仍给出 `systemctl stop` 形式。非托管形态（`ak daemon start` 或 `ak daemon start --foreground` 手工启动）下 `POST /v1/shutdown` 与 `ak daemon shutdown` 行为不变：停止全部程序后退出。

#### Scenario: systemd 托管下 shutdown 被拒绝

- **WHEN** 守护进程由 systemd 拉起运行，发送 `POST /v1/shutdown` 或执行 `ak daemon shutdown`
- **THEN** 请求返回 409（CLI 非零退出），消息包含 `systemctl stop <unit>`；程序状态与守护进程均不受影响

#### Scenario: Windows 服务托管下 shutdown 被拒绝

- **WHEN** 守护进程由 SCM 以 `--service` 模式拉起，发送 `POST /v1/shutdown`
- **THEN** 返回 409，消息包含 `sc stop <name>`；服务继续运行

#### Scenario: 手工启动 shutdown 正常退出

- **WHEN** 用户手工执行 `ak daemon start` 后执行 `ak daemon shutdown`
- **THEN** 守护进程停止全部程序后退出，退出码为 0

### Requirement: 状态投影暴露服务托管来源

`GET /v1/status` 的守护进程信息 SHALL 新增可空字段 `managed_by`，取值为 `systemd`、`scm` 或 `null`（非托管）。既有字段名与语义 MUST NOT 改变，忽略该字段的既有消费者 SHALL 不受影响。

#### Scenario: 托管时字段取值

- **WHEN** 守护进程由 systemd 拉起，请求 `GET /v1/status`
- **THEN** 响应中的 `managed_by` 为 `systemd`（SCM 拉起时为 `scm`）

#### Scenario: 手工启动为 null

- **WHEN** 守护进程由用户手工启动，请求 `GET /v1/status`
- **THEN** 响应中的 `managed_by` 为 `null`，其余字段与既有投影一致

### Requirement: 控制台引导端点

控制面 SHALL 提供只读端点 `GET /v1/webui`，返回 Web 控制台当前可供浏览器访问的状态。响应 SHALL 为 JSON 对象，至少包含：

- `enabled`（布尔）：daemon 配置的 `[webui]` 段是否存在（控制台意图）；
- `serving`（布尔）：控制台是否已成功绑定并伺服（端口占用等失败时为 false）；
- `listen`（字符串）：配置的监听地址（未配置时为内置默认 `127.0.0.1:9877`）；
- `url`（字符串）：浏览器可用的控制台基址（如 `http://127.0.0.1:9877`）。监听地址为通配地址（`0.0.0.0`、`::`）时 SHALL 以回环地址呈现，MUST NOT 输出不可访问的通配地址；
- `auth`（字符串）：`auto`（token 于启动时随机生成）或 `token`（固定 token）；
- `token`（字符串，仅 `auth == "auto"` 时存在）：本次守护进程运行的随机 token。

该端点 SHALL 受与其余 `/v1/*` 相同的准入控制（IPC 形态按端点属主，TCP 形态要求 Bearer 凭据）；未获准入 SHALL 返回 401。随机 token MUST NOT 出现在 `/v1/status`、`/v1/programs*`、任何 `/api/*` 响应或 WebSocket 帧中——它只经此端点向控制面客户端提供。

同一守护进程运行期间，`auth == "auto"` 的 `token` SHALL 保持不变（重复请求返回同一值），除非配置重载改变了控制台 token 模式（见 `webui-api`）。

#### Scenario: auto 模式返回随机 token

- **WHEN** `[webui]` 段存在且未写 `auth_token`，对运行中的守护进程请求 `GET /v1/webui`
- **THEN** 返回 200，`auth` 为 `auto`、`enabled` 与 `serving` 为 true，`token` 为非空字符串

#### Scenario: 固定 token 模式不回显 token

- **WHEN** `[webui] auth_token` 配置为固定字符串，请求 `GET /v1/webui`
- **THEN** 返回 200，`auth` 为 `token`，响应中不含 `token` 字段

#### Scenario: 控制台未启用

- **WHEN** daemon 配置不含 `[webui]` 段，请求 `GET /v1/webui`
- **THEN** 返回 200，`enabled` 与 `serving` 为 false，`url` 为内置默认地址，且不含 `token` 字段

#### Scenario: 随机 token 不出现在状态投影

- **WHEN** `[webui]` 以 auto 模式伺服，分别请求 `GET /v1/status` 与 `GET /v1/programs`
- **THEN** 两者响应均不含随机 token 的任何形式

### Requirement: 控制台打开命令

CLI SHALL 提供顶层子命令 `ak webui`，用于打开 Web 控制台。命令 SHALL 为 daemon-first：经控制面 `GET /v1/webui` 读取控制台状态，MUST NOT 读取或推断控制台的进程内 token。守护进程不可达时 SHALL 输出不可达提示并以退出码 3 退出，MUST NOT 隐式拉起守护进程，也不打印 URL（地址与 auto token 均不可知）。

控制台未启用（`enabled == false`）或未成功伺服（`serving == false`）时，命令 SHALL 以退出码 1 失败，并在错误信息中给出修复命令（启用：`ak config --set webui.listen=<addr>` 配合 `ak config --reload`；伺服失败：查看 daemon 日志与监听地址占用），MUST NOT 打印 URL，MUST NOT 尝试启动浏览器：这是配置问题，不是便利功能的降级。

daemon 报告已启用且正在伺服后，命令 SHALL 在 stdout 打印完整 URL，且该打印 SHALL 发生在可达性探测与浏览器启动**之前**——URL 是命令的交付物，输出模式、默认模式、无图形会话、探测失败与启动失败都必须给出它；探测（至多约 5 秒）与浏览器启动（launcher 可能阻塞到浏览器退出）MUST NOT 延迟或抑制该打印：

- `auth == "auto"` 时 URL SHALL 携带引导查询参数 `?token=<token>`（token 取自 `GET /v1/webui`）；
- `auth == "token"`（固定 token）时 URL MUST NOT 携带 token；
- 打印的就是浏览器将收到的完整地址，不额外包裹文案（MUST NOT 使用 `opening ` 一类前缀），使终端能直接渲染为可点击链接。

命令 SHALL 支持两种不打开浏览器的输出模式（二者互斥），二者打印 URL 后即以 0 退出，且 MUST NOT 向 stderr 输出任何提示：

- `--print-url`：只输出完整 URL；
- `--json`：输出机器可读对象，至少含 `url`、`listen`、`auth` 与 `opened` 字段。`opened` 描述「本次调用是否把 URL 交给系统浏览器且启动成功」；输出模式从不启动浏览器，因此该字段恒为 `false`，调用方 MUST NOT 据此推断默认模式的行为。

默认模式（无 `--print-url` / `--json`）在打印 URL 后决定是否启动浏览器：

- 无图形会话（Linux 且 `DISPLAY` 与 `WAYLAND_DISPLAY` 均未设置；macOS 的 `open` 不依赖这两个变量）时 MUST NOT 探测可达性、MUST NOT 启动浏览器：没有浏览器可开，探测没有意义；
- 有图形会话时 SHALL 先探测控制台可达性（`GET /api/health`，等待其上线的总时长有上界，约 5 秒）：探测成功才调用系统默认浏览器打开该 URL；探测超时或不可达 MUST NOT 启动浏览器（打开一个不应答的地址没有意义）；
- 浏览器启动失败（含系统 launcher 不存在或启动后返回非 0）时 MUST NOT 回退尝试其他 launcher。

无图形会话、探测失败与启动失败三种降级 SHALL 在 stderr 各给出一行提示（分别说明无图形会话、探测失败原因、启动失败原因，并在需要时提示手动打开 stdout 上的 URL），前缀统一为 `ak: warning:`（命令并未失败，MUST NOT 使用 `error:` 前缀），三种路径均以退出码 0 结束。自动打开与可达性探测属于便利功能，MUST NOT 使命令失败，MUST NOT 以退出码 1 表达；退出码 1 只留给「daemon 自述控制台未启用/未伺服」的配置问题。

提权调用（euid 为 0 且调用来自非 root 用户，如 sudo）时，命令 SHALL 把浏览器启动交还给调用者：root 只用于读取控制台状态与探测可达性，浏览器 MUST 以调用者的身份在其图形会话中打开，MUST NOT 以 root 身份启动。此时图形会话的判定 SHALL 以调用者的会话为准（调用者所处终端的环境；取不到时按该用户的运行目录推导），MUST NOT 因 root 自身环境缺少图形变量而判定为无图形会话。定位不到调用者的图形会话时 MUST NOT 启动浏览器，也 MUST NOT 退回以 root 启动，按「浏览器启动失败」降级交付 URL 与一行提示。无调用者可交还的 root（root 登录 shell、`su -`、系统服务）与非 root 直接调用 SHALL 沿用上述既有规则，行为不变。

`ak webui` MUST NOT 修改 daemon 配置、MUST NOT 停止或启动任何受管程序。

#### Scenario: auto 模式一条命令进入控制台

- **WHEN** `[webui]` 以 auto 模式伺服，执行 `ak webui`
- **THEN** stdout 恰为裸 URL（含 `?token=<token>`，不带 `opening ` 前缀，可直接点击），stderr 为空，系统默认浏览器随后被调起，退出码 0

#### Scenario: 固定 token 模式不带 token

- **WHEN** `[webui] auth_token` 为固定值，执行 `ak webui`
- **THEN** stdout 与浏览器打开的地址均不含 `?token=`，凭据门由用户在页面输入固定 token，退出码 0

#### Scenario: URL 先于探测与启动交付

- **WHEN** 存在图形会话，执行 `ak webui`
- **THEN** URL 在探测与浏览器启动开始前即写入 stdout：探测等待与 launcher 阻塞都不会推迟它

#### Scenario: 只打印 URL

- **WHEN** auto 模式下执行 `ak webui --print-url`
- **THEN** stdout 只输出含 `?token=<token>` 的完整 URL，stderr 为空，不探测、不启动浏览器，退出码 0

#### Scenario: JSON 输出

- **WHEN** 执行 `ak webui --json`
- **THEN** stdout 输出含 `url`、`listen`、`auth`、`opened` 的 JSON 对象，stderr 为空，不探测、不启动浏览器，退出码 0

#### Scenario: JSON 的 opened 恒为 false

- **WHEN** 以 `--json` 执行（唯一的 JSON 输出模式）
- **THEN** `opened` 为 `false`：输出模式从不启动浏览器，不存在 `opened` 为 `true` 的 JSON 调用

#### Scenario: 控制台未启用

- **WHEN** daemon 配置不含 `[webui]` 段，执行 `ak webui`
- **THEN** 退出码 1，错误信息含启用控制台的配置命令，stdout 为空（不打印 URL），不启动浏览器

#### Scenario: 守护进程离线

- **WHEN** 守护进程未运行，执行 `ak webui`
- **THEN** 输出守护进程不可达提示，退出码 3，不打印 URL，不尝试启动浏览器，不拉起守护进程

#### Scenario: 无图形会话

- **WHEN** 非提权调用且 Linux 环境下 `DISPLAY` 与 `WAYLAND_DISPLAY` 均未设置，执行 `ak webui`
- **THEN** stdout 恰为完整 URL（一行），stderr 给出一行 `ak: warning:` 无图形会话提示，不探测可达性、不启动浏览器，退出码 0

#### Scenario: 探测失败仍交付 URL

- **WHEN** daemon 报告 `enabled && serving`，但 `/api/health` 在约 5 秒内无应答（例如监听地址被代理抢占或刚 reload 尚未就绪）
- **THEN** stdout 打印完整 URL，stderr 给出一行 `ak: warning:` 失败原因与排查提示，不启动浏览器，退出码 0

#### Scenario: 浏览器启动失败不影响命令成功

- **WHEN** 存在图形会话且探测成功，但系统 launcher 不存在或启动后返回非 0（例如主机没有安装浏览器），执行 `ak webui`
- **THEN** stdout 打印完整 URL，stderr 给出一行 `ak: warning:` 提示（含失败原因与「手动打开 stdout 上的 URL」），退出码 0

#### Scenario: 经 sudo 调用在调用者的桌面打开

- **WHEN** 普通用户在图形会话的终端里执行 `sudo ak webui`，控制台已启用且伺服
- **THEN** 浏览器以该用户身份在其桌面会话中打开 stdout 上的 URL（系统默认浏览器为该用户所设），root 进程自身不启动任何浏览器，退出码 0

#### Scenario: 图形会话以调用者为准

- **WHEN** 经 sudo 调用，root 的环境里 `DISPLAY` 与 `WAYLAND_DISPLAY` 均未设置，而调用者的终端带有图形会话
- **THEN** 命令照常探测并打开浏览器，不输出「无图形会话」提示

#### Scenario: 定位不到调用者的会话

- **WHEN** 经 sudo 调用，但既取不到调用者终端的环境，也无法从该用户的运行目录推导出图形会话
- **THEN** stdout 打印完整 URL，stderr 给出一行 `ak: warning:` 提示手动打开，不以 root 启动浏览器，退出码 0

#### Scenario: 无调用者的 root 行为不变

- **WHEN** 在 root 登录 shell（环境里没有 `SUDO_UID`）中执行 `ak webui`
- **THEN** 按 root 自身环境判定图形会话，行为与交还规则引入之前一致

### Requirement: 浏览器启动命令的跨平台契约

`ak webui`、shell `open` 与 `ak dev` 的非提权调用 SHALL 共用同一浏览器启动命令，
并在 Linux 及其它 Unix、macOS、Windows 上各自把完整 URL 交给系统默认浏览器：Unix 用
`xdg-open <url>`，macOS 用 `open <url>`，Windows 用 `cmd /C start "" "<url>"`。
Windows 上 MUST NOT 让 URL 成为 `start` 的首个带引号参数（`start` 会把它当作窗口
标题，结果是开出一个控制台窗口而不是浏览器）。每条路径 MUST 只启动一个 launcher，
MUST NOT 在失败后回退尝试其他 launcher。

#### Scenario: Unix 与 macOS 直接传 URL

- **WHEN** 在 Linux 或 macOS 上启动浏览器打开控制台 URL
- **THEN** 启动命令为 `xdg-open <url>` 或 `open <url>`，完整 URL 作为唯一参数原样传入

#### Scenario: Windows 以空标题调用 start

- **WHEN** 在 Windows 上启动浏览器打开控制台 URL
- **THEN** 启动命令为 `cmd /C start "" "<url>"`：空标题在前，完整 URL 作为第二个带引号
  参数交给默认浏览器，MUST NOT 退化为开出一个标题为 URL 的控制台窗口

### Requirement: 程序投影的动作清单与退出信息

程序投影 SHALL 携带该程序声明的自定义动作清单 `actions`：每项含 `name`、`command`（声明中的命令模板原文，未做变量替换）与 `timeout`（秒），按名称排序；未声明动作时为空数组。程序投影 SHALL 另含四个可空的字段，描述最近一次结束的运行尝试：子进程以退出码结束时 `last_exit_code` 为该码、`last_exit_signal` 为 `null`；被信号终止时前者为 `null`、后者为信号编号；这两种情况下 `last_exit_duration_secs` 为该次运行的时长（秒），`last_exit_error` 为 `null`。运行尝试未能产生子进程（沙箱准备失败或 spawn 失败）时，`last_exit_code`、`last_exit_signal` 与 `last_exit_duration_secs` 均为 `null`，`last_exit_error` 为守护写下的失败原因。尚未有任何运行尝试结束时四个字段均为 `null`。既有 `last_exit` 字段保留且语义不变。以上字段为增量扩展，随程序投影同源导出到 `/v1/status`、`/v1/programs`、`/api/*` 与 WS 帧，不得只在其中一处出现；仅动作清单发生变化时，WS 增量 SHALL 推送该程序。

#### Scenario: 投影携带动作清单

- **WHEN** 程序声明了 `[program.web.action.rebuild]`（`timeout = 120`），请求 `GET /v1/status`
- **THEN** 该程序的 `actions` 含 `{ name: "rebuild", command: <命令原文>, timeout: 120 }`

#### Scenario: 退出信息结构化

- **WHEN** 程序的子进程运行 4.5 秒后以退出码 3 结束
- **THEN** `last_exit_code` 为 3、`last_exit_signal` 与 `last_exit_error` 为 null、`last_exit_duration_secs` 约为 4.5；随后一次运行被 SIGKILL 终止后 `last_exit_code` 为 null、`last_exit_signal` 为 9

#### Scenario: 未能启动的退出信息

- **WHEN** 最近一次运行尝试因沙箱准备失败或 spawn 失败而没有产生子进程
- **THEN** `last_exit_code`、`last_exit_signal` 与 `last_exit_duration_secs` 为 null，`last_exit_error` 为守护写下的失败原因；此后的一次正常退出把 `last_exit_error` 置回 null

#### Scenario: 动作变更随增量推送

- **WHEN** 一次已生效的配置变更只为某程序新增了一个动作
- **THEN** WS 增量帧推送该程序，其 `actions` 含新动作

#### Scenario: 未声明动作与尚未退出

- **WHEN** 程序没有声明任何动作，且启动后尚未有运行尝试结束
- **THEN** 其 `actions` 为空数组，四个退出字段均为 null

### Requirement: 程序投影携带日志缓冲上限

程序投影 SHALL 携带只读的 `log_buffer_bytes`（整数，字节）：该程序生效的内存日志
缓冲字节上限（含 `log.buffer_size` 按程序/应用/默认层合并后的值，未必等于 daemon
全局默认）。该字段 SHALL 随 `/v1/status`、`/v1/programs`、`/api/*` 与 WS 快照同源
导出，MUST NOT 只在其中一处出现；对旧消费者 MUST 可安全忽略。

#### Scenario: 程序投影携带生效上限

- **WHEN** 某程序未声明覆盖、daemon `log_buffer_size` 为 2MB，请求 `GET /v1/status`
- **THEN** 该程序投影的 `log_buffer_bytes` 为 2097152

#### Scenario: 程序覆盖反映到投影

- **WHEN** 某程序声明 `log.buffer_size = "1MB"` 并已注册/启动，请求 `GET /v1/programs`
- **THEN** 该程序投影的 `log_buffer_bytes` 为 1048576，其他程序仍为全局默认

#### Scenario: 三处投影一致

- **WHEN** 同一时刻读取 `/v1/status` 的程序投影并收到 `/ws` 快照及 `/api/overview`
- **THEN** 三处 `log_buffer_bytes` 完全相同

### Requirement: 连不上守护时的原因诊断

客户端连接控制端点失败时 SHALL 在既有分类提示之外说明可观测的真实原因，退出码与分类标记不变：端点不存在时 SHALL 说明该端点是否为按当前 uid 推导的缺省端点，并在本机存在其他用户的控制端点目录时列出其属主 uid 与路径、说明当前用户无权连接；端点文件存在但无人监听时 SHALL 说明可能是陈旧端点；`tcp://` 连接被拒时 SHALL 说明该地址上没有守护在监听。诊断 SHALL 只读元数据，MUST NOT 连接他人端点、读取他人配置或日志、隐式拉起守护、自动改连其他端点或自动提权，且 MUST NOT 声称他人守护正在运行。

#### Scenario: 缺省端点缺失且本机有其他用户的端点目录

- **WHEN** 当前用户 uid 1000 执行 `ak webui`，缺省端点 `/run/appkeeper/1000/ak.sock` 不存在，且 `/run/appkeeper/0/` 存在且属主为 uid 0
- **THEN** 退出码为 3；错误信息说明该端点按当前 uid 推导、列出 uid 0 的端点目录路径并说明当前用户无权连接其端点，给出以该账户或提权执行、启动自己的守护、在配置里显式写 `[daemon] socket` 等出路；MUST NOT 表述为他人的守护「正在运行」，MUST NOT 尝试连接该端点

#### Scenario: 本机没有其他用户的端点目录

- **WHEN** 缺省端点不存在，且本机读不到任何其他用户的控制端点目录
- **THEN** 退出码为 3；错误信息保持「守护进程不可达」并提示守护是否在运行，MUST NOT 列出不存在的端点

#### Scenario: 端点文件存在但无人监听

- **WHEN** 端点文件存在但连接被拒绝（没有进程在监听），执行任一控制面动词
- **THEN** 退出码为 3；错误信息说明端点文件存在但没有守护在监听、可能是守护退出后留下的陈旧端点，并提示重新启动守护会清理并重新绑定

#### Scenario: tcp 端点无人监听

- **WHEN** 配置指向 `tcp://host:port` 且连接被拒绝
- **THEN** 退出码为 3；错误信息说明该地址上没有守护在监听，并提示核对 `[daemon] socket`

#### Scenario: 权限不足时给出可执行出路

- **WHEN** 端点存在但属主为其他用户，当前用户无权连接
- **THEN** 退出码为 3；错误信息保留属主 uid 与当前用户 uid 的对比与「需要更高权限」，并给出一条可执行的提权示例；MUST NOT 表述为守护进程未运行

#### Scenario: 诊断不改变守护状态

- **WHEN** 任一控制面动词因连不上守护而失败
- **THEN** 不拉起守护进程、不改连其他端点、不以提权方式重试，不读取他人配置或日志；退出码与既有分类一致（不可达、权限不足、凭据被拒均为 3）

#### Scenario: Windows 不枚举其他端点

- **WHEN** 在 Windows 上控制端点不存在
- **THEN** 退出码为 3；错误信息保持既有不可达提示，不枚举其他账户的命名管道端点
