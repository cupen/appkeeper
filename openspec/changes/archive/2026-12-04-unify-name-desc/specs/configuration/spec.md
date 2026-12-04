## MODIFIED Requirements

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
`log` SHALL 是仅含可选字段 `max_size`（大小字符串，如 `"10MB"`；`"0"` 显式禁用轮转）与 `keep`（非负整数，保留归档份数）的表，缺省分别为 `50MB` 与 `2`。内联表写法（`log = { max_size = "10MB", keep = 2 }`）与 section 写法（`[program.<name>.log]`）SHALL 等价；两种写法都不得在同一程序上重复声明。`keep` 与 `max_size` 在 `[program.*]`、`[app]`、daemon `[app-default]` 三层均可用作默认值，按字段分别合并。旧扁平键 `log_max_size` / `log_rotate_keep` SHALL 被校验拒绝（破坏性变更），错误信息 MUST 给出改写后的 `log` 表片段。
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

### Requirement: config --init 初始化

`ak config --init` SHALL 在解析后的 daemon 配置路径生成全新配置文件（父目录不存在时先创建）：渲染 `[daemon]` 表全部已知键（log_level、log_dir、monitor_interval、log_buffer_lines、app_dir、socket）并赋内置默认值，逐键附说明注释；已移除的 `host`、`port` MUST NOT 出现在模板中；`auth_token` SHALL 以注释形式出现在模板中并注明「仅 `socket = "tcp://..."` 形态生效，路径形态下设置将被校验拒绝」；另 SHALL 渲染一段全部注释掉的 `[app-default]` 模板段作为提示；`app_dir` SHALL 渲染相对值 `app.d`（注释说明其相对配置文件所在目录解析）。目标位置已存在任何配置文件时 MUST 拒绝（非零码退出），MUST NOT 覆盖或修改既有文件。init SHALL 连带初始化 app 配置目录：按渲染的 `app_dir` 创建目录，并在其中生成 `example.toml.sample`——内容为全部注释掉的 app 配置模板（`[app]` 表——依次给出 `name` / `desc` 两段注释样例——与含 `desc` 的 `[program.*]` 样例），MUST NOT 含旧键 `description`，已存在时 SHALL 跳过且不报错。成功 SHALL 打印生成的配置文件路径、app 配置目录与后续步骤提示（如 `ak config --edit`、`ak compose`）。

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
