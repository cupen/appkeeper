# foreground-run Specification

## Purpose
定义 `ak dev`：不经过守护进程，以当前用户在当前终端前台运行一份 app 声明，用于
本机开发实例的启动、重启与停止。

## Requirements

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

### Requirement: dev 声明内置变量

`ak dev` SHALL 在解析声明前替换三个内置变量：`CURDIR`（声明文件所在目录的绝对路径）、`PWD`（运行 `ak dev` 时的进程工作目录的绝对路径）、`USER`（调用者用户名：unix 取 `USER` 或 `LOGNAME`，Windows 取 `USERNAME`）。内置值充当默认值，`-e/--env` 显式传入的同名值 SHALL 覆盖内置值；运行环境取不到 `PWD` / `USER` 时该名字 SHALL 不注入，按未知变量原样保留。这三个名字不受「未传值且无默认值的 `${NAME}` 原样保留」规则约束。

#### Scenario: 内置变量替换声明占位符

- **WHEN** 声明位于 `/opt/shop/dev.toml`，同目录存在可执行文件 `debug/sebas`，声明
  写 `command = "${CURDIR}/debug/sebas"` 与 `work_dir = "${PWD}"`，在 `/tmp` 执行
  `ak dev -f /opt/shop/dev.toml`
- **THEN** 程序以 `/opt/shop/debug/sebas` 启动且工作目录为 `/tmp`（`CURDIR` 取声明
  文件所在目录，`PWD` 取运行 `ak dev` 时的进程工作目录）

#### Scenario: -e 覆盖内置变量

- **WHEN** 声明写 `command = "${CURDIR}/bin/web"`，执行 `ak dev -e CURDIR=/srv/other`
- **THEN** 程序以 `/srv/other/bin/web` 启动（显式传值优先于内置值）

#### Scenario: USER 取调用者

- **WHEN** 声明写 `[program.web.env] OWNER = "${USER}"`，当前用户为 `alice`，执行
  `ak dev`
- **THEN** 子进程环境 `OWNER=alice`（调用者用户名，不取程序 `user` 字段的运行身份）

### Requirement: dev 启动失败诊断

`ak dev` SHALL 在程序启动失败时默认打印具体原因，不依赖任何旗标：spawn 失败
（工作目录不存在、exec 失败、身份切换失败等）SHALL 在失败转移行附带错误文本；
子进程在 `startsecs` 内退出时 SHALL 附带 exit code 或 signal；进入 fatal 时 SHALL
附带最后一次失败原因。子进程自身 stdout/stderr 的转发规则不变。

#### Scenario: spawn 失败给出错误文本

- **WHEN** 声明写 `work_dir = "/nonexistent/dir"` 且 `startretries = 1`，执行
  `ak dev`
- **THEN** 输出含 `[<程序名>] restarting (spawn error:` 与带同一原因的 fatal 行，
  不出现子进程输出，退出码为 1

#### Scenario: startsecs 内退出给出 exit code

- **WHEN** 声明写 `command = "sh"`、`args = ["-c", "exit 3"]`、`startsecs = 0.5`，
  执行 `ak dev`
- **THEN** 失败转移行含 `exit code 3`，进入 fatal 后退出码为 1

### Requirement: dev verbose 日志

`ak dev` SHALL 接受可重复的 `-v/--verbose`：未给时保持现有输出、不初始化内部
日志；`-v` SHALL 启用 info 级生命周期日志（启动 PID、重试、退出原因）；`-vv` 及
以上 SHALL 启用 debug 级（含解析后的 command / args / work_dir）。设置了
`RUST_LOG` 时 SHALL 启用日志并以其过滤串为准。`-v` MUST NOT 写入进程环境（避免
子进程继承日志设置），`ak dev` MUST NOT 写任何日志文件。

#### Scenario: -v 打开生命周期日志

- **WHEN** 执行 `ak dev -v`，声明含一个正常启动的程序
- **THEN** stderr 含内部生命周期日志（如 `program[<名>] starting (pid`），程序
  输出与退出码与未加 `-v` 时一致

#### Scenario: -vv 打印 spawn 计划

- **WHEN** 执行 `ak dev -vv`
- **THEN** stderr 含 debug 级 spawn 计划（command / args / work_dir），便于核对
  解析结果

#### Scenario: RUST_LOG 无需 -v 也生效

- **WHEN** 设置 `RUST_LOG=debug` 且执行不带 `-v` 的 `ak dev`
- **THEN** 内部日志按 `RUST_LOG` 输出，且 `RUST_LOG` 指定的过滤串优先于 `-v`

#### Scenario: verbose 不落盘、不污染子进程环境

- **WHEN** 执行 `ak dev -v`
- **THEN** 声明目录与 `app_dir` / `state_dir` / `log_dir` 无新增文件，子进程环境
  不含由 `-v` 注入的 `RUST_LOG`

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

### Requirement: 只以当前用户运行

`ak dev` SHALL 以调用它的当前用户运行全部程序。Unix 上进程 euid 为 0 时 SHALL 以
退出码 2 拒绝并提示本模式不支持 root（去掉 sudo 后重试），MUST NOT 因调用方式
不同而放行：sudo、root 登录与容器内相同。该检查 SHALL 在读取声明之前完成，拒绝时
MUST NOT 启动进程或创建任何文件。Windows 上以提权（管理员）令牌运行时 SHALL 同样
以退出码 2 拒绝。

非 root 下，程序的运行身份 SHALL 按 `process-management`「子进程运行身份」的既有
规则解析与执行：`work_dir`、`env`、`user`、`group`、`umask` 生效；`user` 解析到
别的 uid、或 `group` 不是当前用户所属的组时，SHALL 在启动前以退出码 2 拒绝，
MUST NOT 进入 spawn 失败的重试循环。`HOME` / `USER` / `LOGNAME` / `SHELL` 的取值
规则不变。

#### Scenario: root 下拒绝

- **WHEN** 以 euid 0 执行 `ak dev`（经 sudo、root 登录或容器内均可）
- **THEN** 以退出码 2 退出并提示不支持 root，不启动进程，不产生任何文件

#### Scenario: 跨用户身份不可行时启动前拒绝

- **WHEN** 非 root 用户运行 `ak dev`，而程序声明 `user = "deploy"`（不同 uid）
- **THEN** 以退出码 2 在启动前拒绝并说明原因，不产生重启退避

#### Scenario: 所属组切换放行

- **WHEN** 当前用户属于组 `dev`，程序声明 `group = "dev"`
- **THEN** 程序以该组运行，`ak dev` 不拒绝

#### Scenario: 运行身份字段生效

- **WHEN** 非 root 用户运行 `ak dev`，程序声明 `umask = "0077"` 并创建文件
- **THEN** 子进程创建的文件按 `0o077` 掩码生效，`ak dev` 自身不受影响

### Requirement: 前台编排、重启与健康

`ak dev` SHALL 启动声明中的每一个程序，并按 `priority`（数值小者先）与 `depends_on`
拓扑排序；被依赖程序未进入 `running`（通过 `startsecs` 与健康启动判定）前，依赖
它的程序 MUST NOT 被启动。守护进程「`restart = "no"` 不拉起」的启动门槛 SHALL NOT
适用于本模式：`restart = "no"`（未声明时的内置默认）只表示程序退出后不重启。

启动判定与重启 SHALL 与 `process-management` 的既有语义一致：

- 进程在 `startsecs` 内退出视为启动失败；连续失败超过 `startretries` 后程序进入
  `fatal`，不再自动拉起。
- `on-failure` 在退出码不在 `exit_codes`（缺省仅 0）时重启；`always` 与
  `unless-stopped` 无论如何都重启。`unless-stopped` 在前台会话内 SHALL 按 `always`
  处理（无持久停止记录）。
- 稳态重启 SHALL 使用 `restart_backoff` 起步、`max_restart_backoff` 封顶的指数
  退避；连续运行超过 `backoff_reset_after` 秒后重置退避。
- 配置了 `health_check` 的程序 SHALL 按既有节奏探测；连续失败达到 `health_retries`
  标记 unhealthy，`restart_on_unhealthy = true` 时触发与崩溃一致的重启。状态变化
  SHALL 以事件行写 stderr。

程序进入 `fatal`（成因与 `process-management` 一致：启动重试耗尽、超出重启上限、
依赖不可用）时，`ak dev` SHALL 停止其余已启动的程序（按启动逆序），随后以退出码
1 退出。

#### Scenario: 未写 restart 的声明照常启动

- **WHEN** 声明的程序没有任何 `restart` 字段（内置默认为 `no`），执行 `ak dev`
- **THEN** 该程序被启动并在终端运行；它退出后不重启

#### Scenario: 按 priority 与依赖启动

- **WHEN** 声明中 `web` 的 `priority` 为 10，`worker` 的 `depends_on = ["web"]`
- **THEN** `web` 先启动并通过启动判定，随后才启动 `worker`

#### Scenario: 依赖未就绪时等待

- **WHEN** `worker` 依赖 `web`，且 `web` 尚未进入 `running`
- **THEN** `worker` 保持未启动状态，直到 `web` 运行后才被拉起

#### Scenario: 启动重试耗尽进入 fatal

- **WHEN** 某程序的命令不存在，每次都在 `startsecs` 内退出
- **THEN** 连续失败超过 `startretries` 后该程序进入 `fatal`，stderr 给出原因，
  不再重试

#### Scenario: on-failure 按退出码重启

- **WHEN** 策略为 `on-failure`、`exit_codes` 缺省的程序以退出码 0 退出
- **THEN** 程序进入 `exited` 且不重启；若其以退出码 3 退出，则按退避重启

#### Scenario: always 对干净退出也重启

- **WHEN** 策略为 `always` 的程序以退出码 0 退出
- **THEN** 程序按退避计划重启，`ak dev` 继续运行

#### Scenario: unless-stopped 按 always 处理

- **WHEN** 策略为 `unless-stopped` 的程序在本次前台运行中崩溃
- **THEN** 程序按退避计划重启（本模式不读取也不写入用户停止记录）

#### Scenario: unhealthy 触发重启

- **WHEN** 程序健康检查连续失败达到 `health_retries` 且
  `restart_on_unhealthy = true`
- **THEN** 程序按重启策略重启，stderr 出现 unhealthy 与重启事件行

#### Scenario: fatal 停止其余程序并以 1 退出

- **WHEN** 一个已运行的程序最终进入 `fatal`，同时其他程序仍在运行
- **THEN** 其余程序按启动逆序被优雅停止，`ak dev` 随后以退出码 1 退出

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

### Requirement: 信号与退出码

Unix 上 `ak dev` SHALL 捕获 SIGINT、SIGTERM、SIGQUIT 与 SIGHUP；Windows 上 SHALL
捕获 Ctrl+C 与 Ctrl+Break。收到终止信号后 SHALL：停止一切重启与退避调度 → 按启动
逆序停止全部程序（先请求优雅终止，等待至多 `stop_timeout`，超时后强杀）→ 全部
程序回收后以退出码 130 退出。等待期间 MUST NOT 遗留存活的子进程。单程序直通时，
终端的 Ctrl+C 由终端同时送达 `ak dev` 与子进程，`ak dev` 仍 SHALL 按上述顺序向
子进程请求优雅终止。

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
- **THEN** `worker` 先被停止、`web` 后被停止，全部回收后 `ak dev` 以 130 退出

#### Scenario: Ctrl+C 返回 130

- **WHEN** 单程序直通运行中按下 Ctrl+C
- **THEN** 子进程收到终端的 SIGINT 与 `ak dev` 的优雅终止请求，全部回收后
  `ak dev` 以 130 退出

#### Scenario: 超时后强制终止

- **WHEN** 某程序忽略优雅终止信号
- **THEN** 到达 `stop_timeout` 后该程序被强制终止（独立进程组形态下连同整个
  进程组），`ak dev` 仍以 130 退出，不遗留受管子进程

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
MUST NOT 打开浏览器，也 MUST NOT 输出未打开原因的提示。默认模式下未检测到图形会话时
SHALL 跳过打开、保留 URL 输出，并在终端给出一行说明未打开原因的提示；该提示 MUST NOT
启动任何 launcher，MUST NOT 改变程序运行与退出码。浏览器启动命令的跨平台契约见
`control-plane`「浏览器启动命令的跨平台契约」。

#### Scenario: --no-webui 完全关闭

- **WHEN** 执行 `ak dev --no-webui`
- **THEN** 不监听任何端口、不打印控制台 URL、不启动浏览器，程序行为与既有 dev 一致

#### Scenario: --no-open 只伺服

- **WHEN** 执行 `ak dev --no-open`
- **THEN** 终端仍打印可用 URL，但 MUST NOT 启动浏览器

#### Scenario: 浏览器打开失败只告警

- **WHEN** 默认浏览器启动命令失败
- **THEN** 终端输出告警与 URL，程序继续运行，退出码不受影响

#### Scenario: 无图形会话时说明原因

- **WHEN** Linux 环境下 `DISPLAY` 与 `WAYLAND_DISPLAY` 均未设置，执行不带
  `--no-open` / `--no-webui` 的 `ak dev`
- **THEN** 终端仍打印带 token 的控制台 URL，并另给出一行提示说明未检测到图形会话、
  未打开浏览器；不启动任何 launcher，程序继续运行，退出码不受影响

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
