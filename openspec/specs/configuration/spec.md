# configuration Specification

## Purpose

定义 appkeeper 的分层配置契约：唯一的 daemon 根配置（只做全局：守护进程设置、`app_dir`、`[app-default]` 应用默认值）、随应用部署目录分布的 app 配置（map 接口、扁平字段）、四层字段优先级、校验规则、v0.1 迁移路径与按应用粒度的热更新语义。

## Requirements

### Requirement: daemon 根配置

daemon 配置全局唯一，SHALL 只包含全局内容：`[daemon]`（控制端点、日志、巡检间隔、`app_dir` 应用注册目录）、可选的 `[app-default]`（全部应用共享的默认值表，字段名与程序字段一致）与可选的 `[webui]`（内嵌控制台段：`listen` 监听地址；段存在即启用控制台，`listen` 缺省 `127.0.0.1:9877`）。daemon 配置 MUST NOT 承载任何应用专属内容：应用条目（如 `[[app]]`）、应用名、配置路径等 SHALL 被校验直接拒绝。`app_dir` 缺省为 daemon 配置文件同级的 `app.d` 目录（生产默认落位 `/etc/appkeeper/app.d`）。`daemon.log_dir` 缺省为 `/tmp/appkeeper/logs`（绝对路径，不随 daemon 配置文件位置漂移）；配置的 `log_dir` MUST 为绝对路径，相对路径 SHALL 被校验拒绝（守护进程拒绝启动）。daemon 配置默认路径 SHALL 为 Linux `/etc/appkeeper/daemon.toml`、Windows `%ProgramData%\appkeeper\daemon.toml`（机器级路径，服务账号可读），并 SHALL 可用 `-c/--config` 覆盖。Windows 上当 `%ProgramData%` 路径不存在而旧默认路径 `%APPDATA%\appkeeper\daemon.toml` 存在时，SHALL 回退读取旧路径以兼容既有安装。daemon 配置文件不存在时守护进程 SHALL 以内置默认值空启动，首次写入时创建。

`daemon.socket` SHALL 为非空字符串，缺省为 `/run/appkeeper/<uid>/ak.sock`（unix）与 `\\.\pipe\<用户名>.sock`（Windows）。该值 URL 形态自识别：`tcp://host:port` 前缀声明 TCP 形态控制端点，其它非空值为本地 IPC 路径（语义见 `control-plane` 能力规范）。`daemon.auth_token` SHALL 为条件键：`socket` 为 `tcp://` 形态时必配（非空字符串），`socket` 为路径形态时 MUST NOT 被设置。`[daemon]` 表 SHALL NOT 包含 `host`、`port` 两个键：出现即 SHALL 被校验拒绝并指明该键已移除（端点统一由 `socket` 的 URL 表达）。

`daemon.state_dir` SHALL 为可选键，声明守护进程持久状态的目录，配置时必须为绝对路径（相对路径 SHALL 被校验拒绝）。未配置时按以下顺序推导生效值：进程环境中的 `STATE_DIRECTORY`（systemd 由 unit 的 `StateDirectory=` 注入）→ 平台 State 缺省：unix 上有效 uid 为 0 时 `/var/lib/appkeeper/<uid>`、非 root 时 `$XDG_STATE_HOME/appkeeper`（未设置则 `~/.local/state/appkeeper`）；Windows 上服务模式（`--service`）为 `%ProgramData%\appkeeper\state`、控制台形态为 `%LOCALAPPDATA%\appkeeper\state`。生效值 SHALL 与 `log_dir` 相互独立：改动 `log_dir` MUST NOT 改变状态的落位与内容。目录无法创建或不可写时，守护进程 SHALL 告警并回退使用生效 `log_dir`，MUST NOT 因此拒绝启动。

#### Scenario: 全新机器空启动

- **WHEN** 在没有任何 daemon 配置文件的机器上执行 `ak daemon start`
- **THEN** 守护进程以默认设置启动，受管程序为空，控制平面正常可用，控制台不伺服

#### Scenario: daemon 配置中的应用条目被拒绝

- **WHEN** daemon 配置中出现 `[[app]]` 等应用专属条目
- **THEN** 校验失败并报未知字段，守护进程拒绝以该配置启动

#### Scenario: 缺省日志目录固定

- **WHEN** daemon 配置未声明 `log_dir`，守护进程拉起任一程序并产生输出
- **THEN** 程序日志写入 `/tmp/appkeeper/logs`，与 daemon 配置文件所在目录无关

#### Scenario: app_dir 缺省名为 app.d

- **WHEN** daemon 配置未声明 `app_dir`，执行 `ak compose ./proc --name abc` 完成注册
- **THEN** 注册记录写入 daemon 配置文件同级的 `app.d/abc.toml`（Linux 生产默认 `/etc/appkeeper/app.d/abc.toml`）

#### Scenario: 显式 app_dir 覆盖默认名

- **WHEN** daemon 配置显式声明 `app_dir = "apps"`
- **THEN** 注册记录写入该 `apps` 目录，缺省名 `app.d` 不生效

#### Scenario: 缺省 socket 路径含 uid 分层

- **WHEN** daemon 配置未声明 `socket`，以 uid 1000 启动守护进程
- **THEN** 控制端点为 `/run/appkeeper/1000/ak.sock`，`/run/appkeeper` 存在且权限为 `0755`

#### Scenario: tcp 形态声明控制端点

- **WHEN** daemon 配置声明 `socket = "tcp://127.0.0.1:7310"` 与非空 `auth_token`
- **THEN** 守护进程以 TCP 形态启动并监听该端点，不创建 socket 文件

#### Scenario: 已移除的键导致校验失败

- **WHEN** daemon 配置中残留 `host` 或 `port` 任一键，执行 `ak validate` 或 `ak daemon start`
- **THEN** 校验失败并指明该键已移除及其替代（端点由 `socket` 的 URL 表达），守护进程拒绝以该配置启动

#### Scenario: IPC 形态下 auth_token 被拒绝

- **WHEN** daemon 配置声明缺省或路径形态的 `socket`，同时设置了 `auth_token`，执行 `ak validate` 或 `ak daemon start`
- **THEN** 校验失败并说明 `auth_token` 仅属于 `tcp://` 形态，守护进程拒绝以该配置启动

#### Scenario: Windows 默认配置路径为机器级

- **WHEN** 在 Windows 上未传 `-c/--config` 执行任何 CLI 命令，且 `%ProgramData%\appkeeper\daemon.toml` 存在
- **THEN** 使用该机器级路径作为 daemon 配置（Linux 仍为 `/etc/appkeeper/daemon.toml`）

#### Scenario: 旧 Windows 配置路径兼容回退

- **WHEN** 在 Windows 上 `%ProgramData%\appkeeper\daemon.toml` 不存在，而 `%APPDATA%\appkeeper\daemon.toml` 存在
- **THEN** 读写该旧路径的配置，命令行为与升级前一致

#### Scenario: state_dir 显式配置优先

- **WHEN** daemon 配置声明 `state_dir = "/srv/appkeeper/state"`，且进程中存在 `STATE_DIRECTORY`
- **THEN** 守护进程的持久状态写入该显式路径，`STATE_DIRECTORY` 被忽略

#### Scenario: state_dir 采用 systemd 注入目录

- **WHEN** daemon 配置未声明 `state_dir`，进程环境含 `STATE_DIRECTORY=/var/lib/appkeeper/0`
- **THEN** 守护进程的持久状态写入 `/var/lib/appkeeper/0`

#### Scenario: state_dir 相对路径被拒绝

- **WHEN** daemon 配置声明 `state_dir = "state"`
- **THEN** 校验失败并说明该键必须为绝对路径，守护进程拒绝以该配置启动

#### Scenario: state_dir 不可写时回退日志目录

- **WHEN** 生效 `state_dir` 无法创建或不可写
- **THEN** 守护进程告警并改用生效 `log_dir` 保存状态，正常启动并继续守护程序

### Requirement: app 配置

每个应用的配置本体 SHALL 存放在其部署目录，默认文件名 `appkeeper.toml`，注册时可指定任意路径。app 配置 SHALL 由可选的 `[app]` 表（应用级默认值、应用名、说明与注册微调 flag 的落点）与一或多个 `[program.<name>]` 映射表组成：映射键即程序名，程序表 MUST NOT 再写 `name` 字段（程序名只由映射键承载）。程序字段 SHALL 采用简化写法：`work_dir`（工作目录）、`env`（环境变量表）、`user`（Unix 运行身份：用户名或数字 uid；缺省不写表示继承守护进程的有效用户，MUST NOT 把用户名写入配置文件）、`group`（Unix 主组：组名或数字 gid；缺省取目标用户的 passwd 主组，可单独使用而不声明 `user`）、`umask`（Unix 文件创建掩码：八进制字符串，如 `"0027"`；缺省继承守护进程 umask）、`log`（日志轮转表，下详）、`health_check`（单字符串，按协议前缀分发：`http(s)://` 为 HTTP 探测、`tcp://` 为 TCP 连通、其余视为探测命令行）；`health_interval`/`health_timeout`/`health_retries`/`health_start_period` 为可选节奏字段。`command` SHALL 支持单行带参写法（如 `"python -m http.server 8000"`，按 shell 词法规则拆分为 argv、不经过 shell），与显式 `args` 数组互斥。`user` SHALL 在配置解析期解析为 uid/gid/附加组/HOME 等身份信息：值既非系统账号也非可解析的数字 uid 时 SHALL 被校验拒绝。`group` SHALL 同样在解析期解析为 gid：组名不存在或数字 gid 不可解析 SHALL 被校验拒绝。`umask` SHALL 在解析期按八进制校验：非八进制字符、超过 4 位或大于 `0o777` 的值 SHALL 被校验拒绝。三个字段在 Windows 平台出现 SHALL 被校验拒绝（明确说明仅 Unix 支持）。
`log` SHALL 是含可选字段 `max_size`（大小字符串，如 `"10MB"`；`"0"` 显式
禁用轮转）、`keep`（非负整数，保留归档份数）与 `buffer_size`（内存日志缓冲字节
预算，大小字符串，如 `"2MB"`；必须大于 0，缺省取全局 `log_buffer_size`，内置
缺省 `"2MB"`）的表；`max_size` / `keep` 缺省分别为 `50MB` 与 `2`。内联表写法与
section 写法（`[program.<name>.log]`）SHALL 等价；两种写法都不得在同一程序上重复
声明。`max_size`、`keep`、`buffer_size` 在 `[program.*]`、`[app]`、daemon
`[app-default]` 三层均可用作默认值，按字段分别合并；`buffer_size` 与全局键的
优先级见「日志缓冲字节上限配置」。旧扁平键 `log_max_size` / `log_rotate_keep` SHALL 被校验拒绝（破坏性变更），错误信息 MUST 给出改写后的 `log` 表片段。
`[app]` 表 SHALL 接受两个元数据字段。`name`（可选，应用名）：出现时 MUST 通过标识符字符集校验，且等于该 app 注册记录的文件名（不含 `.toml`），不一致 SHALL 被校验拒绝并指明声明的 name 与记录文件名两者。`desc`（可选说明）：给人看的文字，MUST NOT 超过 2048 字符，允许换行，不得含其他控制字符，除此之外任意 Unicode 均可；SHALL NOT 参与寻址或任何唯一性判定。两者均为纯元数据，不构成程序定义差异。app MUST NOT 另设独立的显示名字段：应用名即标识，展示文字一律写 `desc`。

`[program.<name>]` 表 SHALL 接受可选的 `desc` 字段，作为该程序自己的说明，约束与 `[app] desc` 相同；未声明时该程序的说明取所属 app 的 `desc`。`desc` MUST NOT 出现在 daemon 的 `[app-default]` 表中（说明不是可设默认值的运行字段）。

旧键 `description` 与 `id` SHALL 被校验拒绝（破坏性变更）：前者 MUST 给出 `desc = "…"` 形式的改写片段，后者 MUST 说明应用名即注册记录文件名、可删除该键或改写为 `name = "<记录文件名>"`。散装程序记录（`app_dir/adhoc/`）不是 app：其 `[app]` 表仅作元数据与默认值来源，只接受 `desc`（旧版 `ak run --desc` 的落点，继续作为该程序的说明被读取），出现 `name` SHALL 被校验拒绝并说明该记录不是 app；`ak run` 生成的新记录 MUST NOT 写 `[app]` 表，说明写进程序表的 `desc`。

#### Scenario: 最小 app 配置可用

- **WHEN** 部署目录 `appkeeper.toml` 只写 `[program.api]` 与其 `command = "python -m http.server 8000"`
- **THEN** `ak compose .` 即可注册，程序名为 `api`，参数经拆分后按默认值运行

#### Scenario: 健康检查按协议分发

- **WHEN** 程序声明 `health_check = "tcp://127.0.0.1:5432"`
- **THEN** 该程序的健康检查为 TCP 连通探测，无需再声明类型字段

#### Scenario: 缺省阈值触发轮转

- **WHEN** 程序未声明 `log` 表，某流日志超过 50MB 后继续输出
- **THEN** 当前文件被轮转并压缩归档，该流盘上最多保留 2 份归档

#### Scenario: 显式禁用轮转

- **WHEN** 程序声明 `log = { max_size = "0" }`
- **THEN** 该程序的日志不轮转，文件持续追加不设上限

#### Scenario: 未声明 user 继承守护进程身份

- **WHEN** 程序未声明 `user`，守护进程以 uid 1000 运行
- **THEN** 该程序以 uid 1000 拉起，解析依据是守护进程的有效 uid，而不是 CLI 进程的 `$USER` 环境变量

#### Scenario: user 指向不存在的账号被拒绝

- **WHEN** 程序声明 `user = "no-such-account"` 且系统中不存在该账号
- **THEN** `ak validate` 与 `ak compose up` 预检均报校验错误，且不启动任何进程、不写盘

#### Scenario: Windows 声明 user 被拒绝

- **WHEN** 在 Windows 上加载声明了 `user`、`group` 或 `umask` 的程序配置
- **THEN** 校验失败并明确提示这些字段仅 Unix 支持

#### Scenario: 数字 uid 被接受

- **WHEN** 程序声明 `user = "1000"` 且系统中存在 uid 1000 的账号
- **THEN** 该程序按 uid 1000 的身份解析并通过校验

#### Scenario: group 缺省取目标用户主组

- **WHEN** 程序声明 `user = "deploy"` 且未声明 `group`
- **THEN** 该程序的主组为 deploy 的 passwd 主组

#### Scenario: group 显式覆盖主组

- **WHEN** 程序声明 `user = "deploy"` 与 `group = "www-data"`
- **THEN** 该程序以 deploy 的 uid、www-data 的 gid 运行，deploy 的附加组仍保留

#### Scenario: group 独立于 user 使用

- **WHEN** 程序只声明 `group = "www-data"` 而未声明 `user`
- **THEN** 运行用户仍为守护进程的有效用户，主组切换为 www-data

#### Scenario: 不存在的 group 被拒绝

- **WHEN** 程序声明 `group = "no-such-group"`
- **THEN** `ak validate` 与 compose 预检均报校验错误，不启动进程、不写盘

#### Scenario: umask 按八进制解析

- **WHEN** 程序声明 `umask = "0027"`
- **THEN** 解析得到 `0o027` 并通过校验

#### Scenario: 非法 umask 被拒绝

- **WHEN** 程序声明 `umask = "08"` 或 `umask = "1000"`
- **THEN** 校验失败并指出该字段必须是取值不超过 `0o777` 的八进制字符串

#### Scenario: log 内联表与 section 等价

- **WHEN** 一个程序写 `log = { max_size = "10MB", keep = 3 }`，另一个程序写 `[program.x.log]` 下的 `max_size = "10MB"` 与 `keep = 3`
- **THEN** 两个程序解析出的日志策略完全相同

#### Scenario: 旧日志键被拒绝并给出迁移片段

- **WHEN** 程序仍声明 `log_max_size = "10MB"` 或 `log_rotate_keep = 2`
- **THEN** 校验失败，错误信息指出 `log_max_size` / `log_rotate_keep` 已移除，并给出 `log = { max_size = "10MB", keep = 2 }` 形式的改写片段

#### Scenario: id 与记录文件名一致

> 标题为既有场景锚点；现行声明的键为 `name`。

- **WHEN** app 配置声明 `[app] name = "shop-web"`，注册记录为 `app_dir/shop-web.toml`
- **THEN** `ak validate` 通过，寻址与状态投影均以 `shop-web` 为应用名

#### Scenario: id 与记录文件名不一致被拒绝

> 标题为既有场景锚点；现行声明的键为 `name`。

- **WHEN** app 配置声明 `[app] name = "shop"`，而注册记录为 `app_dir/shop-web.toml`
- **THEN** `ak validate` 失败并指明声明的 name 与记录文件名；守护进程检测期隔离该 app（上报错误并保持旧定义，未加载者不拉起）

#### Scenario: 旧键 description 被拒绝并给出迁移片段

- **WHEN** app 配置仍写 `[app] description = "演示应用"`
- **THEN** 校验失败，错误信息指出 `description` 已改名为 `desc`，并给出 `desc = "演示应用"` 形式的改写片段

#### Scenario: 显示名约束被校验

> 标题为既有场景锚点；独立的显示名已移除，`name` 一律按应用名规则校验。

- **WHEN** 注册记录为 `app_dir/shop-web.toml` 的 app 配置写 `[app] name = "商城前台"`
- **THEN** 校验失败，错误指明声明的 name 与记录文件名不一致，并提示说明文字应写入 `desc`

#### Scenario: 散装记录不是 app

- **WHEN** `app_dir/adhoc/agent.toml` 的 `[app]` 表写 `name = "agent"`
- **THEN** 校验失败，错误信息说明散装记录不是 app、其元数据表只接受 `desc`

#### Scenario: 散装记录的描述

- **WHEN** `app_dir/adhoc/agent.toml` 的程序表写 `[program.agent] desc = "本机采集代理"`，或旧版记录把 `desc = "本机采集代理"` 写在 `[app]` 表
- **THEN** 校验通过，`ak ps` 中该程序行的 DESCRIPTION 列显示「本机采集代理」

#### Scenario: 旧键 id 被拒绝并说明去向

- **WHEN** app 配置仍写 `[app] id = "shop-web"`
- **THEN** 校验失败，错误信息说明应用名即注册记录文件名，可删除 `id` 或改写为 `name = "shop-web"`

#### Scenario: 程序级 desc

- **WHEN** app `shop` 的程序 `web` 写 `[program.web] desc = "前台页面"`，另一程序 `api` 未写 `desc`，而 `[app] desc = "商城"`
- **THEN** 校验通过；状态投影中 `web` 的 `program_desc` 为「前台页面」，`api` 的 `program_desc` 为 `null` 而 `description` 为「商城」

#### Scenario: desc 约束被校验

- **WHEN** `[app] desc` 或某程序的 `desc` 超过 2048 字符，或含换行以外的控制字符
- **THEN** 校验失败，错误信息指明 `desc` 的长度与控制字符约束

#### Scenario: app-default 不接受 desc

- **WHEN** daemon 配置的 `[app-default]` 写 `desc = "统一说明"`
- **THEN** 校验失败，错误信息指出 `desc` 不是可设默认值的字段

### Requirement: 字段优先级

同一字段 SHALL 按以下优先级取值（从高到低）：`[program.*]` 显式字段 > app 配置 `[app]` 表（注册微调 flag 落点，部署人可手改）> daemon `[app-default]` > 内置默认。`priority` 为应用级字段，仅存在于 `[app]` 与 `[app-default]` 层；`restart`（取代既有 `autorestart` 与 `autostart` 两个旧字段）为程序级字段，可在 `[app]` 与 `[app-default]` 层作应用级默认值。`log` 表 SHALL 按表内字段逐个参与上述优先级合并，而不是整表替换：程序只声明 `log.max_size` 时，`log.keep` 仍从更高层未设置时回落到 `[app]`、`[app-default]` 与内置默认。`log.buffer_size` 另以 `daemon.log_buffer_size` 作为 `[app-default]` 与内置默认
之间的全局默认（见「日志缓冲字节上限配置」）。

#### Scenario: app 层默认生效

- **WHEN** `[app]` 设置 `restart = "on-failure"`，程序未显式声明
- **THEN** 该应用内程序按 on-failure 运行

#### Scenario: daemon 默认兜底

- **WHEN** daemon `[app-default]` 设 `restart_backoff = 2.0`，app 配置未在任何层级声明
- **THEN** 程序按 2 秒重启间隔运行

#### Scenario: 程序显式字段最高

- **WHEN** 某程序显式声明 `restart = "no"`，而 `[app]` 与 `[app-default]` 均为 always
- **THEN** 该程序按 no 运行，同应用其他程序不受影响

#### Scenario: log 表逐字段合并

- **WHEN** `[app]` 设置 `log = { keep = 5 }`，某程序只声明 `log = { max_size = "10MB" }`
- **THEN** 该程序的有效策略为 `max_size = "10MB"`、`keep = 5`，未因整表替换丢失 app 层默认

### Requirement: app_dir 注册目录

daemon 配置指定的 `app_dir` SHALL 集中存放全部已注册应用的链接，且链接 SHALL 作为注册记录本体：守护进程与 `ak ps --all` 通过扫描 `app_dir` 发现应用。注册成功时自动以应用名创建 `<name>.toml` 链接指向 app 配置本体（优先符号链接，平台不允许时回退硬链接）。链接 MUST 因任何原因（权限不足、平台限制等）无法建立时，注册 SHALL 视为失败：错误信息 MUST 指明 `app_dir` 路径与修复方式（如 sudo、目录归属）并以非零码退出，MUST NOT 输出注册成功。app 配置本体 MUST 始终以部署目录中的原件为准，链接仅为集中查看的投影；compose/remove SHALL 同步维护链接，发现链接缺失或悬空时 SHALL 告警。

#### Scenario: 注册后自动链接

- **WHEN** 在部署目录执行 `ak compose . --name web` 成功且平台支持符号链接
- **THEN** `app_dir/web.toml` 出现并指向部署目录中的配置本体，本体内容变化即时可见

#### Scenario: 链接创建被拒绝

- **WHEN** 链接无法建立（如 `app_dir` 归属其他用户且当前用户无写权限，或 Windows 未开启符号链接权限且非同卷）
- **THEN** 注册失败：错误信息指明 `app_dir` 不可写与修复方式，退出码非 0，`app_dir` 中不出现链接，守护进程不感知该应用

### Requirement: 校验规则

配置校验 SHALL 拒绝未知字段（拼写错误报错而非忽略）、空的应用（无任何 `[program.*]`）、超出合法范围的数值字段。应用名（即注册记录文件名；`[app] name` 声明时须与之一致，不一致 SHALL 被校验拒绝并指明两者）、程序名与自定义动作名 SHALL 仅由英文字母、数字、下划线与连字符组成（`[A-Za-z0-9_-]+`），含其它字符的名字（含点号、空格、非 ASCII 字符）SHALL 被校验拒绝（破坏性收紧：此前合法的含点号等名字在升级后校验失败，需改名）。`command` 非空且单行拆分与显式 `args` 不得同时出现；`health_check` 字符串 SHALL 在加载期按协议解析并校验。`daemon.log_dir` SHALL 为绝对路径：相对路径或空值 SHALL 被校验拒绝，守护进程 MUST 拒绝启动并在错误信息中指明字段与修复方式。`daemon.socket` SHALL 为非空字符串，空值 SHALL 被校验拒绝；`tcp://` 形态值 SHALL 可解析（host 非空、端口 1–65535），无法解析 SHALL 被校验拒绝。端点形态与凭据 SHALL 满足组合约束（与 `command`/`args` 互斥同类）：`socket` 为 `tcp://` 且 `auth_token` 为空 SHALL 被校验拒绝；`socket` 为路径形态且设置了 `auth_token` SHALL 被校验拒绝。`webui.listen` SHALL 为非空且可解析的 `host:port`（端口 1–65535），非法值 SHALL 被校验拒绝。程序名 SHALL 在全部已注册应用之间全局唯一：注册与 reload 时检测到跨应用重名 SHALL 拒绝并指明冲突双方。`depends_on` 引用 SHALL 允许跨应用，成环在注册/校验期被拒绝。自定义动作定义 SHALL 随配置解析一并校验：`command` 非空、`timeout` 大于 0、引用的变量名全部已知、动作名不与内置动作保留字（start、stop、restart、signal、reload、shutdown）冲突。`[app]` 的身份元数据 SHALL 按「app 配置」所列约束校验（`name` 与记录文件名一致、`desc` 的长度与控制字符约束、散装记录只接受 `desc`）；旧键 `description` 与 `id` MUST 被校验拒绝，并分别给出 `desc` 改写片段与应用名去向说明，MUST NOT 静默忽略。

#### Scenario: 跨应用程序名冲突被拒绝

- **WHEN** 注册一个其程序名与已注册程序重名的 app 配置
- **THEN** 注册失败，错误指明重名程序与冲突的双方应用

#### Scenario: 单行 command 与 args 冲突

- **WHEN** 程序同时写 `command = "python -m server"` 与 `args = ["-m", "server"]`
- **THEN** 校验失败，提示二者互斥

#### Scenario: 相对 log_dir 拒绝启动

- **WHEN** daemon 配置声明 `log_dir = "logs"`（相对路径）并执行 `ak daemon start` 或 `ak validate`
- **THEN** 校验失败，错误信息指明 `daemon.log_dir` 必须为绝对路径，守护进程不启动

#### Scenario: 非法字符名被拒绝

- **WHEN** app 配置声明 `[program."my.web"]` 或应用名含空格等 `[A-Za-z0-9_-]` 之外的字符
- **THEN** 校验失败，错误指明名字仅允许英文字母、数字、下划线与连字符

#### Scenario: 未知动作变量被拒绝

- **WHEN** 动作 command 引用 `${program.api.hello}`（`hello` 非内置变量字段）
- **THEN** validate 与 reload 校验失败，错误指明未知变量名

#### Scenario: 动作占用保留字被拒绝

- **WHEN** app 配置声明 `[program.api.action.stop]`
- **THEN** 校验失败，错误指明动作名与内置动作保留字冲突

#### Scenario: 空 socket 值被拒绝

- **WHEN** daemon 配置声明 `socket = ""`
- **THEN** 校验失败并指出 `daemon.socket` 必须为非空字符串

#### Scenario: 已移除的 daemon 键被拒绝

- **WHEN** daemon 配置的 `[daemon]` 表出现 `port = 7310`
- **THEN** 校验失败并指明 `port` 已移除、端点由 `socket` 的 URL 表达；MUST NOT 静默忽略该键

#### Scenario: tcp 缺 token 组合被拒绝

- **WHEN** daemon 配置声明 `socket = "tcp://127.0.0.1:7310"` 且未设置 `auth_token`，执行 `ak validate` 或 `ak daemon start`
- **THEN** 校验失败并说明 `tcp://` 形态必须配置 `auth_token`，守护进程不启动

#### Scenario: tcp 端口越界被拒绝

- **WHEN** daemon 配置声明 `socket = "tcp://127.0.0.1:99999"`
- **THEN** 校验失败并说明端口必须为 1–65535

#### Scenario: 声明 id 与记录文件名不一致

> 标题为既有场景锚点；现行声明的键为 `name`。

- **WHEN** 注册记录为 `app.d/shop-web.toml` 的 app 配置声明 `[app] name = "shop"`
- **THEN** 校验失败，错误指明声明值为 `shop`、记录文件名为 `shop-web`，并给出改 `name` 或改记录文件名两种修复方式

#### Scenario: 声明 id 字符非法

> 标题为既有场景锚点；现行声明的键为 `name`。

- **WHEN** app 配置声明 `[app] name = "shop.web"`
- **THEN** 校验失败，错误指明应用名仅允许英文字母、数字、下划线与连字符

#### Scenario: 已移除的 description 键被拒绝

- **WHEN** app 配置的 `[app]` 表出现 `description = "x"`
- **THEN** 校验失败并指明 `description` 已改名为 `desc`，给出 `desc = "x"` 改写片段；MUST NOT 静默忽略该键

### Requirement: v0.1 旧配置迁移

v0.1 的单文件配置（`[daemon]` + `[[program]]` 数组）SHALL 可通过 `ak compose <旧文件>` 直接导入：导入器 SHALL 以独立的旧版 schema 解析，将 `[[program]]` 转写为 `[program.*]` 映射并注册为一个应用，`[daemon]` 段被检测并提示需要并入 daemon 配置；导入 MUST NOT 修改原文件。

#### Scenario: 一键迁移旧配置

- **WHEN** 对 v0.1 的 `config.toml` 执行 `ak compose config.toml`
- **THEN** 其中全部程序注册为一个应用并可被守护进程拉起，输出提示 `[daemon]` 段需并入 daemon 配置，原文件内容未变

### Requirement: 按应用粒度的热更新

reload SHALL 重扫 `app_dir` 注册并重读全部 app 配置本体与 daemon 配置，但仅将差异记为**待应用（pending）**变更并输出预览，MUST NOT 停止、重启或拉起任何程序（应用由 apply 触发，见 apply-workflow 能力）。**唯一例外**：`[webui]` 段的启用/关闭/`listen` 变更 SHALL 由 reload 立即热应用（见 webui-api「配置驱动的控制台生命周期」），MUST NOT 进入 pending。**另一例外**：仅 `desc` 变化（`[app] desc` 或任一 `[program.*] desc`）的 app 文件 SHALL 视为纯元数据变化——不进入 pending、不需要 apply；重扫时运行态元数据 SHALL 立即刷新，MUST NOT 停止或重启任何程序，状态投影自下一个巡检周期起反映新值。守护进程 SHALL 周期性自动执行该重扫，`ak config --reload`（见「config 子命令」）触发一次立即重扫。单个 app 文件非法时 SHALL 隔离失败——该 app 不进入 pending、保持旧定义继续运行并上报错误，其余 app 照常检出。跨应用校验失败时本轮 SHALL 整体不形成 pending。daemon 配置中守护进程自身字段变更（`[webui]` 段之外）SHALL 尽量热应用（如日志级别），无法热更的字段（如控制端点 `socket`）SHALL 在 pending 预览中明确提示需要重启守护进程。

#### Scenario: 单个 app 文件损坏不影响其他

- **WHEN** 重扫时 app B 的配置存在语法错误，app A 的配置正常且已修改
- **THEN** A 的变更进入 pending，B 保持旧定义继续运行，错误信息被上报

#### Scenario: reload 只检出不应用

> 本变更后 CLI 触发入口为 `ak config --reload`（标题为既有场景锚点，现行行为以下文为准）。

- **WHEN** app A 的程序 `web` 配置已修改且正在运行，执行 `ak config --reload`
- **THEN** 输出包含 `web` 的 pending 预览，进程未被停止或重启

#### Scenario: 不可热更字段提示

> `port` 为已移除键，本变更按现行 `socket` 单键端点表述（标题为既有场景锚点，现行行为以下文为准）。

- **WHEN** daemon 配置的 `socket` 被修改为另一端点，执行 `ak config --reload`
- **THEN** pending 预览提示控制端点变更需重启守护进程方可生效，控制面仍监听旧端点

#### Scenario: 移除注册立即生效

- **WHEN** 守护进程运行中执行 `ak remove <app>`
- **THEN** `app_dir` 链接即时清理，该 app 的移除进入 pending，其程序在
  apply 前继续运行

#### Scenario: 仅改显示名不产生 pending

> 标题为既有场景锚点；独立的显示名已移除，说明即 `desc`。

- **WHEN** app `shop-web` 的 `[app] desc` 由「演示」改为「商城前台演示」，程序定义未变
- **THEN** 重扫后 pending 为空、全部程序 pid 不变，`ak ps` 的 DESCRIPTION 列与 webui 自下一个巡检周期起显示新说明

#### Scenario: 程序级 desc 热生效

- **WHEN** 散装程序 `agent` 的记录中 `[program.agent] desc` 被修改，程序定义未变
- **THEN** 重扫后 pending 为空、pid 不变，状态投影中该程序的 `program_desc` 为新值

### Requirement: validate 子命令

`ak validate` SHALL 校验 daemon 配置及 `app_dir` 中全部已注册 app 配置本体；`ak validate <path>` SHALL 单独校验一个 app 配置文件。通过时输出应用与程序清单并以 0 退出；失败时输出全部错误并以非零码退出；两种情况均 MUST NOT 启动任何进程。

#### Scenario: 校验通过

- **WHEN** 对合法的 daemon 配置与全部 app 配置执行 validate
- **THEN** 输出应用/程序清单，退出码 0，无进程被启动

#### Scenario: 校验失败

- **WHEN** 任一文件存在错误时执行 validate
- **THEN** 逐条列出错误（含文件与应用归属），退出码非 0

### Requirement: config 子命令

`ak config` SHALL 作为 daemon 配置文件的统一本地管理入口，动作由 flag 指定：`--set`（写入，可重复）、`--get`（读取）、`--delete`（删除，可重复）、`--edit`（编辑器编辑）、`--init`（初始化）、`--reload`（触发守护进程重载，本变更新增）；本地动作一次调用 SHALL 只执行一类（`--set`/`--get`/`--delete` 可各自多键，`--edit` 与 `--init` 不与其他本地动作同用），无任何动作 flag 时 SHALL 打印用法帮助并以 0 退出。目标文件为解析后的 daemon 配置路径（全局 `-c/--config` 可覆盖，缺省平台位置）。

除 `--reload` 外，config SHALL 保持纯本地文件操作：MUST NOT 依赖运行中的 daemon，MUST NOT 直接改变运行态（写入生效经由 `--reload` 触发的重载与既有 apply 流程）。`--reload` SHALL 经控制端点调用既有 `/v1/reload` 端点（端点形态由目标配置的 `socket` 值决定，`tcp://` 形态自动携带 `auth_token` 凭据），使守护进程重读 daemon 配置并触发一次立即重扫（语义见本能力「按应用粒度的热更新」与 `apply-workflow`）；`--reload` 可单独使用，也可与写动作（`--set`/`--delete`/`--edit`）组合——本地动作成功后随即触发重载，任一步失败即以非零码退出；与 `--get`/`--init` 组合 SHALL 为用法错误（退出码 2）。重载成功 SHALL 输出确认与 pending 摘要（daemon 提示、app 级增删与程序级变更），语义与原顶层 `ak reload` 一致。守护进程离线时 `--reload` SHALL 输出不可达提示并以退出码 3 退出，MUST NOT 拉起守护进程；守护进程上报重载失败（如 `[webui]` 段非法）SHALL 以非零码退出并展示回传错误。daemon 在线且本次本地写动作改写了文件而未附 `--reload` 时，SHALL 在输出中提示执行 `ak config --reload`（或附 `--reload` 重跑本命令）方可生效；在线检测 SHALL 经控制端点进行，MUST NOT 依赖任何硬编码端口。

#### Scenario: 无动作打印帮助

- **WHEN** 执行 `ak config`
- **THEN** 打印六个动作 flag 的用法说明，以 0 退出

#### Scenario: 离线可用

- **WHEN** daemon 未运行，执行 `ak config --set log_buffer_size=4MB`
- **THEN** 文件被写入并校验通过，输出中说明 daemon 当前离线、下次启动生效

#### Scenario: 动作互斥

- **WHEN** 同时给定 `--init` 与 `--get log_level`
- **THEN** 以非零码退出并说明一次只能执行一类动作

#### Scenario: --reload 触发立即重扫

- **WHEN** daemon 在线时执行 `ak config --reload`
- **THEN** 守护进程重读 daemon 配置并立即重扫，重载输出含 pending 摘要（`ak ps` 的 PENDING 列与摘要行同见），命令以 0 退出

#### Scenario: --reload 离线退出 3

- **WHEN** daemon 未运行时执行 `ak config --reload`
- **THEN** 输出守护进程不可达提示，以退出码 3 退出，MUST NOT 拉起守护进程

#### Scenario: 写动作与 --reload 一步生效

- **WHEN** daemon 在线且配置无 `[webui]` 段，执行 `ak config --set webui.listen=127.0.0.1:9877 --reload`
- **THEN** 文件写入成功后守护进程随即重载，控制台立即在该地址伺服（见 `webui-api`），命令以 0 退出

#### Scenario: --reload 与读取动作互斥

- **WHEN** 执行 `ak config --get log_level --reload`
- **THEN** 以退出码 2 报用法错误，不发起任何控制面请求

#### Scenario: 在线写后提示重载入口

- **WHEN** daemon 在线时执行 `ak config --set log_level=debug`（未附 `--reload`）
- **THEN** 文件写入成功，输出提示执行 `ak config --reload`（或附 `--reload` 重跑）后方生效

### Requirement: config --set 写入

`ak config --set key=value` SHALL 仅接受 `[daemon]` 表的已知键白名单：`log_level`、`log_dir`、`monitor_interval`、`log_buffer_size`、`app_dir`、`socket`、`auth_token`、`state_dir`，值按目标字段类型解析（`monitor_interval` 为正浮点、`log_buffer_size` 为正的尺寸字符串（KB/MB/GB 或纯字节数，沿用大小解析；0、负数或未知单位拒绝）、`log_level` 限定既有日志级别集合、`log_dir`/`app_dir`/`socket`/`state_dir` 为非空字符串、`auth_token` 为非空字符串）；未知键或类型不符 MUST 拒绝并以非零码退出，不落盘。已移除的 `host`、`port` 与 `log_buffer_lines` SHALL 与非白名单键同等对待：以非零码拒绝，并在错误信息中指明该键已移除及其替代（`host`/`port` 由 `socket` 的 URL 表达，`log_buffer_lines` 由 `log_buffer_size` 表达），MUST NOT 接受写入。写入 SHALL 采用读-改-写：文件中未被本次触碰的键、顺序与注释 SHALL 保持原样；写后 SHALL 对整个配置做整体校验（含端点形态与凭据的组合约束、`state_dir` 绝对路径约束），校验失败 MUST 回滚为原文件内容（磁盘上不留半成品）并以非零码退出。daemon 配置文件不存在时 set MUST 拒绝并提示先执行 `--init`。`--set` SHALL 可重复以一次写入多个键。成功 SHALL 打印写入的键与新值；目标 daemon 在线时 SHALL 提示需 reload 生效。

#### Scenario: 强类型拒绝

- **WHEN** 执行 `ak config --set log_buffer_lines=abc` 或 `ak config --set foo=1`
- **THEN** 非零码退出并说明类型不符/未知键，配置文件内容不变

#### Scenario: 已移除的键拒绝写入

- **WHEN** 执行 `ak config --set port=7311`
- **THEN** 非零码退出并说明 `port` 已移除、端点由 `socket` 表达，配置文件内容不变

#### Scenario: 校验失败回滚

- **WHEN** 对 `socket = "tcp://127.0.0.1:7310"` 的配置执行 `ak config --delete auth_token`
- **THEN** 命令非零退出（整体校验不通过），文件内容保持写入前的原样（含注释）

#### Scenario: 未触碰内容保持

- **WHEN** 对一份带手工注释与自定义键序的合法配置执行 `--set socket=tcp://127.0.0.1:7310`（随后补写 `auth_token` 通过整体校验）
- **THEN** 仅被触碰的键改变，其余键的顺序、值与全部注释保持原样

#### Scenario: 缺失文件拒绝

- **WHEN** daemon 配置文件不存在，执行 `ak config --set log_level=debug`
- **THEN** 非零码退出，提示先执行 `ak config --init`

#### Scenario: state_dir 写入与校验

- **WHEN** 执行 `ak config --set state_dir=/srv/appkeeper/state`，随后执行 `ak config --set state_dir=state`
- **THEN** 第一次写入成功并落盘；第二次因非绝对路径被整体校验拒绝，文件保持第一次写入后的内容

#### Scenario: 旧缓冲键拒绝写入

- **WHEN** 执行 `ak config --set log_buffer_lines=2000`
- **THEN** 非零码退出并说明 `log_buffer_lines` 已移除、改用 `log_buffer_size`，配置文件内容不变

### Requirement: config --get 读取

`ak config --get <key>` SHALL 接受与 set 相同的白名单裸键名，打印该键的生效值：配置文件中显式设置了该键 SHALL 打印文件值，未设置 SHALL 打印内置默认值（如 `socket` 未配置打印按 uid / 用户名推导的缺省路径，`log_dir` 未配置打印平台缺省路径，`state_dir` 未配置打印当前进程环境下的平台 State 缺省路径——服务形态的实际取值由 systemd 注入，可能与 CLI 打印结果不同；`auth_token` 未配置打印空串）。输出 SHALL 仅为值本身（便于脚本消费）。未知键 MUST 以非零码拒绝；已移除的 `host`、`port`、`log_buffer_lines` SHALL 被拒绝并指明其已移除及替代键。配置文件不存在时 SHALL 等价于全默认配置（所有键返回内置默认值）。`--get` SHALL 可重复以一次读取多个键（每键一行 `key=value` 形式；单键时仅打印值）。

#### Scenario: 回退内置默认

- **WHEN** 配置文件存在但未写 `log_buffer_size`，执行 `ak config --get log_buffer_size`
- **THEN** 打印 `2MB`，以 0 退出

#### Scenario: 文件值优先

- **WHEN** 配置文件写了 `log_level = "debug"`，执行 `ak config --get log_level`
- **THEN** 打印 `debug`

#### Scenario: socket 缺省按 uid 推导

- **WHEN** 配置文件未写 `socket`，以 uid 1000 执行 `ak config --get socket`
- **THEN** 打印 `/run/appkeeper/1000/ak.sock`

#### Scenario: auth_token 缺省打印空串

- **WHEN** 配置文件未写 `auth_token`，执行 `ak config --get auth_token`
- **THEN** 打印空行，以 0 退出

#### Scenario: 已移除的键拒绝读取

- **WHEN** 执行 `ak config --get port`
- **THEN** 非零码退出并说明该键已移除、端点由 `socket` 表达

#### Scenario: 文件缺失全默认

- **WHEN** daemon 配置文件不存在，执行 `ak config --get log_dir`
- **THEN** 打印平台缺省日志目录

#### Scenario: state_dir 未配置打印平台缺省

- **WHEN** 配置文件未写 `state_dir`，以非 root 用户执行 `ak config --get state_dir` 且环境无 `STATE_DIRECTORY`
- **THEN** 打印 `$XDG_STATE_HOME/appkeeper`（未设置时 `~/.local/state/appkeeper`），以 0 退出

#### Scenario: 已移除的缓冲键拒绝读取

- **WHEN** 执行 `ak config --get log_buffer_lines`
- **THEN** 非零码退出并说明该键已移除、改用 `log_buffer_size`

### Requirement: config --delete 删除

`ak config --delete <key>` SHALL 按 TOML 点路径解析删除目标：省略表名的裸键 SHALL 视为 `[daemon]` 表内叶键的简写；`表.键` 形式 SHALL 删除指定表内的叶键；点路径解析命中已知表名时 SHALL 删除整张表。可删除目标 SHALL 受与 set/get 相同的已知键白名单约束（本能力当前仅 `[daemon]` 8 键：含 `socket`、`auth_token` 与 `state_dir`，不含已移除的 `host` / `port`）。删除 SHALL 使目标回到「未配置」态：有内置默认值的键随删除回退默认值；未被触碰的键、顺序与注释 SHALL 保持原样；写后 SHALL 整体校验并原子落盘（校验失败回滚不落盘），daemon 在线时 SHALL 提示需 reload 生效。目标在文件中本不存在时 SHALL 幂等成功（文件不变，输出说明无变化）；未知键或未知表 MUST 以非零码拒绝且文件不变。daemon 配置文件不存在时 delete MUST 拒绝并提示先执行 `--init`。`--delete` SHALL 可重复以一次删除多个目标。

#### Scenario: 删键回退内置默认

- **WHEN** 配置文件写了 `log_level = "debug"`，执行 `ak config --delete log_level`
- **THEN** 文件中 `log_level` 行被移除、其余内容（含注释与键序）原样，`config --get log_level` 此后打印默认值 `info`

#### Scenario: 目标不存在幂等成功

- **WHEN** 配置文件未设置 `socket`，执行 `ak config --delete socket`
- **THEN** 以 0 退出，文件内容不变，输出说明该键本未设置

#### Scenario: 未知键拒绝

- **WHEN** 执行 `ak config --delete foo`
- **THEN** 非零码退出并说明未知键，配置文件内容不变

#### Scenario: 删除与回滚

- **WHEN** 一次 `--delete` 使整体配置非法（如 `tcp://` 形态下删除 `auth_token`）
- **THEN** 命令非零退出，文件内容保持写入前的原样（含注释）

#### Scenario: 删除 state_dir 回退平台缺省

- **WHEN** 配置文件写了 `state_dir = "/srv/appkeeper/state"`，执行 `ak config --delete state_dir`
- **THEN** 该行被移除，`config --get state_dir` 此后打印平台 State 缺省路径

### Requirement: config --edit 编辑

`ak config --edit` SHALL 沿用原 `edit` 子命令语义：用 `$VISUAL`（优先）或 `$EDITOR`（均未设置时取平台默认：Unix `vi`、Windows `notepad`）打开解析后的 daemon 配置路径；配置文件不存在时 SHALL 先连同父目录创建再打开；编辑器退出后 SHALL 校验该配置，合法以 0 退出、非法逐条输出错误并以 2 退出且文件保持编辑器保存的内容不回滚；编辑器启动失败或异常退出以非零码退出。

#### Scenario: 编辑后校验通过

- **WHEN** 编辑器中写入合法配置并正常退出
- **THEN** 校验通过，以 0 退出

#### Scenario: 保存非法配置

- **WHEN** 编辑器中写入未知字段并退出
- **THEN** 错误逐条列出、退出码 2，文件保持编辑器保存的内容

### Requirement: config --init 初始化

`ak config --init` SHALL 在解析后的 daemon 配置路径生成全新配置文件（父目录不存在时先创建）：渲染 `[daemon]` 表全部已知键（log_level、log_dir、monitor_interval、log_buffer_size、app_dir、socket）并赋内置默认值，逐键附说明注释；已移除的 `host`、`port` MUST NOT 出现在模板中；`auth_token` SHALL 以注释形式出现在模板中并注明「仅 `socket = "tcp://..."` 形态生效，路径形态下设置将被校验拒绝」；另 SHALL 渲染一段全部注释掉的 `[app-default]` 模板段作为提示；`app_dir` SHALL 渲染相对值 `app.d`（注释说明其相对配置文件所在目录解析）。目标位置已存在任何配置文件时 MUST 拒绝（非零码退出），MUST NOT 覆盖或修改既有文件。init SHALL 连带初始化 app 配置目录：按渲染的 `app_dir` 创建目录，并在其中生成 `example.toml.sample`——内容为全部注释掉的 app 配置模板（`[app]` 表——依次给出 `name` / `desc` 两段注释样例——与含 `desc` 的 `[program.*]` 样例），MUST NOT 含旧键 `description`，已存在时 SHALL 跳过且不报错。成功 SHALL 打印生成的配置文件路径、app 配置目录与后续步骤提示（如 `ak config --edit`、`ak compose`）。

#### Scenario: 全新机器初始化

- **WHEN** 在既无配置文件也无 app 目录的机器执行 `ak config --init`
- **THEN** 生成含全部默认值与注释的 daemon 配置文件、app 配置目录及 `example.toml.sample`，打印路径与下一步提示，以 0 退出；模板含注释掉的 `auth_token` 行与形态说明，`ak validate` 通过

#### Scenario: 拒绝覆盖既有配置

- **WHEN** daemon 配置文件已存在，执行 `ak config --init`
- **THEN** 非零码退出，说明文件已存在拒绝初始化，既有文件内容不变

#### Scenario: example 样例不参与加载

- **WHEN** init 完成后执行 `ak ps --all`（或触发注册表扫描）
- **THEN** `example.toml.sample` 不作为应用出现（`.sample` 后缀不被注册表扫描）

#### Scenario: 重复 init 幂等安全

- **WHEN** 连续两次执行 `ak config --init`（第二次前已手工删除 daemon 配置文件但保留 app 目录与 example）
- **THEN** 第二次成功重建配置文件，`example.toml.sample` 保持原样未被改写

#### Scenario: 样例展示身份三段

> 标题为既有场景锚点；现行只有 `name` 与 `desc` 两段。

- **WHEN** init 生成 `example.toml.sample`
- **THEN** 注释掉的 `[app]` 段依次给出 `name`、`desc` 两个样例，并说明 `name` 须等于注册记录文件名；不含 `description` 与 `id`

#### Scenario: 模板含字节预算键

- **WHEN** 执行 `ak config --init` 并检查生成的模板
- **THEN** 模板含 `log_buffer_size` 与其内置默认值 `"2MB"`，不含 `log_buffer_lines`

### Requirement: restart 字段域与旧字段兼容

`restart` SHALL 是唯一的启动/重启策略字段（docker 字面量语义），值域为字符串 `no` | `on-failure` | `always` | `unless-stopped`：

- `no`：退出后不重启；守护进程启动（及 apply 引入新程序）时不自动拉起。
- `on-failure`：退出码不在 `exit_codes` 期望列表（默认仅 0）时重启；守护进程启动时拉起。
- `always`：无论退出码如何都重启；守护进程启动时无条件拉起（不受用户停止记录影响）。
- `unless-stopped`：无论退出码如何都重启；守护进程启动时若无「用户停止」持久化记录则拉起，有记录则保持停止（记录的写入与清除见 process-management 能力的重启策略 requirement）。

解析 SHALL 接受宽容写法：布尔 `false` 等价 `"no"`；四层级联到底均未设置（留空）时 SHALL 取内置默认 `"no"`。守护语义的开箱体验由模板引导：`ak config --init` 生成的 `[app-default]` SHALL 显式写入 `restart = "always"`，仓库随附的 daemon 配置模板同步。

旧字段兼容（弃用别名，仅读取）：`autorestart`（`never` 映射 `no`，`on-failure`/`always` 原值）与 `autostart`（布尔，应用级）SHALL 继续可读，读取时按以下规则归并为 `restart`：`autostart = false` → `no`；`autostart = true`（或未设置）且 `autorestart = X` → `X` 的映射值；`autostart = true` 且 `autorestart = "never"` → `no`，并 SHALL 输出迁移警告（该组合的「守护启动拉起」行为在新模型中不存在）。同一层级同时显式出现新旧字段 SHALL 被校验拒绝（歧义，指明二者不得混用）。所有写入路径（compose 微调 flag、run ad-hoc、脚手架生成、模板）SHALL 只写新字段 `restart`。

#### Scenario: false 与留空等价 no

- **WHEN** 程序声明 `restart = false`，另一程序未声明 `restart` 且各级层级均未设置
- **THEN** 两个程序均按 `no` 运行：退出不重启，守护进程启动不拉起

#### Scenario: 新旧字段同现被拒绝

- **WHEN** 同一程序同时声明 `restart = "always"` 与 `autorestart = "on-failure"`
- **THEN** 校验失败，错误指明新旧字段不得混用，配置被拒绝

#### Scenario: 旧字段组合迁移告警

- **WHEN** 既有 app 配置声明 `autostart = true` 与 `autorestart = "never"`
- **THEN** 按 `restart = "no"` 读取并输出迁移警告，说明「守护启动拉起 + 不重启」组合在新模型中不存在

#### Scenario: init 模板保持开箱守护

- **WHEN** 执行 `ak config --init` 后以模板默认值注册并启动程序
- **THEN** 模板 `[app-default]` 的 `restart = "always"` 生效，程序崩溃自动拉起、守护重启自动恢复

### Requirement: 动作定义表

app 配置 SHALL 支持在 `[program.<name>]` 下声明自定义动作表 `[program.<name>.action.<action-name>]`：map 键即动作名。字段 SHALL 仅有 `command`（字符串，必填；支持 TOML 多行字符串书写长命令，或显式调用外部脚本并自选解释器）与 `timeout`（秒数，可省略，缺省 30，必须大于 0）。`command` 的执行行为契约见 actions 规范。内置变量 SHALL 以 `${域.名.字段}` 形式引用，可用变量 SHALL 为：`program.<name>.pid`、`program.<name>.state`、`program.<name>.app`、`program.<name>.work_dir`、`program.<name>.log_dir`、`app.<name>.path`、`daemon.pid`、`daemon.host`、`daemon.port`、`daemon.log_dir`、`daemon.app_dir`；跨程序引用 SHALL 允许（程序名全局唯一）。程序未运行时其 `pid` 变量 SHALL 替换为空串。

#### Scenario: 最小动作定义可用

- **WHEN** 程序 api 声明 `[program.api.action.flush]` 且 `command = "curl -fsS http://127.0.0.1:8080/flush"`
- **THEN** validate 通过，动作可经 `appkeeper action api flush` 执行

#### Scenario: 多行长命令与显式脚本调用

- **WHEN** 动作 command 使用 TOML 多行字符串书写多行命令，或书写 `bash scripts/upgrade.sh` 调用外部脚本
- **THEN** 校验通过，执行时命令文本整体交给平台 shell，脚本相对路径按程序 work_dir 解析

#### Scenario: timeout 缺省与非法值

- **WHEN** 动作未写 timeout，或写 `timeout = 0` / 负数
- **THEN** 未写时以 30 秒缺省生效；0 与负数校验失败并指明字段

### Requirement: webui 配置段

daemon 配置的 `[webui]` 段 SHALL 由 config 子命令按统一键表机制管理：`config --set webui.listen=<addr>` 写入监听地址（写入即开启控制台，reload 后生效或热生效）、`config --get webui.listen` 打印生效值（段未配置时 SHALL 回退内置默认 `127.0.0.1:9877`）、`config --delete webui` 删除整段（即关闭控制台）。键表机制、类型校验、读改写与原子落盘 SHALL 与 `[daemon]` 键一致（见 config 子命令相关 requirement）。`webui.listen` 值 SHALL 为非空的 `host:port` 形式：无法解析或为空 SHALL 被校验拒绝（写入期与加载期一致拒绝）。

`[webui]` 段 SHALL 另含 `auth_token` 键，其生效值 SHALL 为 `auto` 或非空固定 token：

- 未配置该键时生效值 SHALL 为保留值 `auto`：守护进程启动时随机生成 token（生成、保存与轮换规则见 `webui-api`「配置驱动的控制台生命周期」）。`config --get webui.auth_token` 在未配置时 SHALL 打印 `auto`（生效值语义，与 `webui.listen` 回退默认一致）。
- 显式写入 `auth_token = "auto"` SHALL 与未配置等价；小写 `auto` 为保留关键字，不能作为固定 token 字面量。
- 其它非空字符串 SHALL 按固定 token 使用；空值 SHALL 被校验拒绝。
- 控制台不存在免鉴权模式：开启控制台即要求凭据（鉴权语义见 `webui-api` 能力规范），因此 `ak validate` MUST NOT 再输出「控制台缺少 auth_token」类警告。

控制台 SHALL 保留 TCP 监听，MUST NOT 因控制面改用 socket 而要求浏览器经本地 IPC 端点访问。`[webui]` 段内未知键 SHALL 被校验拒绝。

#### Scenario: config 开启控制台

- **WHEN** 执行 `ak config --set webui.listen=127.0.0.1:9877`（daemon 离线）
- **THEN** daemon 配置文件新增 `[webui]` 段且整体校验通过，输出说明离线时下次启动生效

#### Scenario: config 关闭控制台

- **WHEN** 配置含 `[webui]` 段，执行 `ak config --delete webui`
- **THEN** 该段整体从文件移除（其余内容含注释保持原样），守护在线时输出需 reload 提示

#### Scenario: 非法 listen 拒绝写入

- **WHEN** 执行 `ak config --set webui.listen=9877`（缺 host）或 `ak config --set webui.listen=`（空值）
- **THEN** 非零码退出并说明值必须是 `host:port`，配置文件内容不变

#### Scenario: 段内未知键校验拒绝

- **WHEN** daemon 配置的 `[webui]` 段内出现未知键（如 `auth = true`），执行 `ak validate` 或 `ak daemon start`
- **THEN** 校验失败并指明该未知字段，守护进程拒绝以该配置启动

#### Scenario: 配置控制台 token

- **WHEN** 执行 `ak config --set webui.auth_token=<token>`
- **THEN** `[webui]` 段新增 `auth_token` 键且整体校验通过；控制台 reload 后要求该固定 token

#### Scenario: 未配置 token 的生效值为 auto

- **WHEN** `[webui]` 段存在但未写 `auth_token`，执行 `ak config --get webui.auth_token`
- **THEN** 打印 `auto`，配置文件不被改写

#### Scenario: 显式 auto 等价于默认

- **WHEN** 执行 `ak config --set webui.auth_token=auto`，随后启动守护进程
- **THEN** 校验通过，控制台以 auto 模式伺服（启动时随机生成 token）

#### Scenario: 空 webui token 被拒绝

- **WHEN** 执行 `ak config --set webui.auth_token=`
- **THEN** 非零码退出并说明值必须为 `auto` 或非空字符串，配置文件内容不变

#### Scenario: 未鉴权警告不再出现

- **WHEN** `[webui]` 段存在且未写 `auth_token`，执行 `ak validate`
- **THEN** 校验通过且不输出「控制台缺少 auth_token / 任何本地用户可访问」类警告

### Requirement: 程序沙箱配置

程序 SHALL 支持可选 `sandbox` 表，仅含 `cpu`、`mem`、`file` 三个字段。内联表 `sandbox = { cpu = 2, mem = "100MB", file = [...] }` 与 `[program.<name>.sandbox]` section 写法 SHALL 等价，同一程序 MUST NOT 同时使用两种写法。未知字段 SHALL 按现有配置规则拒绝。首期该表仅支持 `[program.*]` 层，不纳入 `[app]` 或 daemon `[app-default]` 的默认字段合并。

`file` SHALL 是字符串数组，每项为绝对目录路径加 `:r` 或 `:rw` 后缀；目录必须存在且经解析后仍为目录，符号链接、权限和路径可访问性错误 SHALL 在校验时报告。`:r`/`:rw` 之外的权限后缀、空路径、相对路径、文件路径与非法数组类型 SHALL 被拒绝。同一路径出现冲突权限时，以更宽的 `rw` 为准。

`sandbox` 出现在非 Linux 平台 SHALL 被配置加载与校验拒绝，即使为 `sandbox = {}`；错误 MUST 说明该表仅支持 Linux。首期不支持 `filesystem` 别名、网络字段、`deny` 规则、单文件规则、`file` 的字符串简写或自动创建目录。

#### Scenario: 内联表与 section 等价

- **WHEN** 分别加载使用内联 `sandbox = { cpu = 2 }` 与 `[program.demo.sandbox] cpu = 2` 的同义配置
- **THEN** 两者解析出相同的程序沙箱定义与行为

#### Scenario: 未知沙箱字段被拒绝

- **WHEN** 程序声明 `sandbox = { network = [] }` 或 `sandbox = { filesystem = [] }`
- **THEN** 校验失败并指出未知字段，不将未知字段解释为网络或文件隔离

#### Scenario: 文件规则语法校验

- **WHEN** 程序的 `file` 含相对路径、单文件路径、无权限后缀或 `:w` 权限
- **THEN** 校验失败并说明合法形式为存在的绝对目录加 `:r` 或 `:rw`

#### Scenario: 重复路径取更宽权限

- **WHEN** 程序对同一目录同时声明 `:r` 与 `:rw`
- **THEN** 该目录按 `:rw` 生效，不因书写顺序变成只读

#### Scenario: 默认层不合并沙箱

- **WHEN** daemon `[app-default]` 或 `[app]` 表声明 `sandbox`
- **THEN** 校验失败并说明首期只支持 `[program.*]` 的沙箱声明

### Requirement: 日志缓冲字节上限配置

`[daemon] log_buffer_size` SHALL 作为每个程序内存日志缓冲的全局默认字节预算：
尺寸字符串（沿用大小解析：KB/MB/GB 按 1024 进制，也接受纯字节数），必须大于 0，
缺省 `"2MB"`（2×1024² 字节）。按程序覆盖 SHALL 通过 `log.buffer_size`
（`[program.<名>.log]`，或 `[app] log` / `[app-default] log` 的默认值）完成；
优先级从高到低为：`[program.*] log.buffer_size` > `[app] log.buffer_size` >
`[app-default] log.buffer_size` > `daemon.log_buffer_size` > 内置 `"2MB"`。
`ak dev` SHALL 按声明的 `log.buffer_size` 与 `-c` 的 `[app-default]` 生效，不读取
`[daemon] log_buffer_size`（未传时用内置 2MB）；dev 仍忽略 `max_size` / `keep`
轮转字段。旧键 `daemon.log_buffer_lines` SHALL 被移除：daemon 配置、`ak validate`、
`ak config --set` / `--get` / `--delete` 遇到它 SHALL 以校验/用法错误拒绝并提示改用
`log_buffer_size`，MUST NOT 静默忽略或按行解释；`ak config --init` 模板 MUST NOT 再
渲染旧键。上限在程序对象创建/重建时定型，重载配置不追溯调整已运行程序已存在的缓冲。

#### Scenario: 缺省 2MB 预算

- **WHEN** daemon 与声明均未配置日志缓冲大小
- **THEN** 每个程序的 out+err 合计字节预算为 2×1024² 字节（`log_buffer_size` 生效值 `"2MB"`）

#### Scenario: daemon 全局键覆盖默认

- **WHEN** `[daemon] log_buffer_size = "4MB"` 且程序未声明 `log.buffer_size`
- **THEN** 每个程序的内存日志缓冲预算为 4×1024² 字节

#### Scenario: 按程序覆盖优先于全局

- **WHEN** `[daemon] log_buffer_size = "4MB"`，某程序 `log.buffer_size = "1MB"`
- **THEN** 该程序预算为 1×1024² 字节，其他程序仍为 4×1024² 字节

#### Scenario: log 表逐层合并 buffer_size

- **WHEN** `[app] log = { buffer_size = "3MB" }`，某程序声明 `log = { max_size = "10MB" }`
- **THEN** 该程序的 `buffer_size` 取 3MB（app 层），`max_size` 不被整表替换丢失

#### Scenario: dev 读取声明覆盖

- **WHEN** `ak dev` 的声明某程序写 `log.buffer_size = "1MB"`，未传 `-c`
- **THEN** 该 dev 实例中该程序的缓冲预算为 1MB，不读取系统 daemon 配置的 `log_buffer_size`

#### Scenario: dev 仍忽略轮转字段

- **WHEN** `ak dev` 的声明某程序写 `log = { max_size = "10MB", buffer_size = "1MB" }`
- **THEN** dev 不写日志文件、不轮转，仅按 1MB 内存预算生效；轮转字段被忽略并在出现时提示

#### Scenario: 非法尺寸被拒绝

- **WHEN** `[daemon] log_buffer_size = "0"`、负数、未知单位或无法解析
- **THEN** 配置校验失败并指明该字段，不启动/不落盘

#### Scenario: 旧键被拒绝

- **WHEN** daemon 配置或命令行使用 `log_buffer_lines`
- **THEN** 以错误拒绝并提示改用 `log_buffer_size`；旧按行语义不生效
