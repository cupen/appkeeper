## MODIFIED Requirements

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

## ADDED Requirements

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
