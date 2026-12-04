## MODIFIED Requirements

### Requirement: app 配置

每个应用的配置本体 SHALL 存放在其部署目录，默认文件名 `appkeeper.toml`，注册时可指定任意路径。app 配置 SHALL 由可选的 `[app]` 表（应用级默认值、app 身份三段元数据与注册微调 flag 的落点）与一或多个 `[program.<name>]` 映射表组成：映射键即程序名，程序表 MUST NOT 再写 `name` 字段（`name` 专指 app 的显示名，程序没有显示名）。程序字段 SHALL 采用简化写法：`work_dir`（工作目录）、`env`（环境变量表）、`user`（Unix 运行身份：用户名或数字 uid；缺省不写表示继承守护进程的有效用户，MUST NOT 把用户名写入配置文件）、`group`（Unix 主组：组名或数字 gid；缺省取目标用户的 passwd 主组，可单独使用而不声明 `user`）、`umask`（Unix 文件创建掩码：八进制字符串，如 `"0027"`；缺省继承守护进程 umask）、`log`（日志轮转表，下详）、`health_check`（单字符串，按协议前缀分发：`http(s)://` 为 HTTP 探测、`tcp://` 为 TCP 连通、其余视为探测命令行）；`health_interval`/`health_timeout`/`health_retries`/`health_start_period` 为可选节奏字段。`command` SHALL 支持单行带参写法（如 `"python -m http.server 8000"`，按 shell 词法规则拆分为 argv、不经过 shell），与显式 `args` 数组互斥。`user` SHALL 在配置解析期解析为 uid/gid/附加组/HOME 等身份信息：值既非系统账号也非可解析的数字 uid 时 SHALL 被校验拒绝。`group` SHALL 同样在解析期解析为 gid：组名不存在或数字 gid 不可解析 SHALL 被校验拒绝。`umask` SHALL 在解析期按八进制校验：非八进制字符、超过 4 位或大于 `0o777` 的值 SHALL 被校验拒绝。三个字段在 Windows 平台出现 SHALL 被校验拒绝（明确说明仅 Unix 支持）。
`log` SHALL 是仅含可选字段 `max_size`（大小字符串，如 `"10MB"`；`"0"` 显式禁用轮转）与 `keep`（非负整数，保留归档份数）的表，缺省分别为 `50MB` 与 `2`。内联表写法（`log = { max_size = "10MB", keep = 2 }`）与 section 写法（`[program.<name>.log]`）SHALL 等价；两种写法都不得在同一程序上重复声明。`keep` 与 `max_size` 在 `[program.*]`、`[app]`、daemon `[app-default]` 三层均可用作默认值，按字段分别合并。旧扁平键 `log_max_size` / `log_rotate_keep` SHALL 被校验拒绝（破坏性变更），错误信息 MUST 给出改写后的 `log` 表片段。
`[app]` 表 SHALL 接受三个身份元数据字段。`id`（可选）：出现时 MUST 等于该 app 注册记录的文件名（不含 `.toml`），不一致 SHALL 被校验拒绝并指明声明的 id 与记录文件名两者。`name`（可选显示名）：给人看的标签，去除首尾空白后 MUST 非空、单行且不超过 128 字符，不得含控制字符，除此之外任意 Unicode 均可；SHALL NOT 参与寻址，不要求跨 app 唯一；未声明时显示层回落到 app id。`desc`（可选描述）：MUST NOT 超过 2048 字符，允许换行，不得含其他控制字符。三者均为纯元数据，不构成程序定义差异。旧键 `description` SHALL 被校验拒绝（破坏性变更），错误信息 MUST 给出 `desc = "…"` 形式的改写片段。散装程序记录（`app_dir/adhoc/`）不是 app：其 `[app]` 表仅作元数据与默认值来源，只接受 `desc`，出现 `id` 或 `name` SHALL 被校验拒绝并说明该记录不是 app。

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

- **WHEN** app 配置声明 `[app] id = "shop-web"`，注册记录为 `app_dir/shop-web.toml`
- **THEN** `ak validate` 通过，寻址与状态投影均以 `shop-web` 为 app id

#### Scenario: id 与记录文件名不一致被拒绝

- **WHEN** app 配置声明 `[app] id = "shop"`，而注册记录为 `app_dir/shop-web.toml`
- **THEN** `ak validate` 失败并指明声明的 id 与记录文件名；守护进程检测期隔离该 app（上报错误并保持旧定义，未加载者不拉起）

#### Scenario: 旧键 description 被拒绝并给出迁移片段

- **WHEN** app 配置仍写 `[app] description = "演示应用"`
- **THEN** 校验失败，错误信息指出 `description` 已改名为 `desc`，并给出 `desc = "演示应用"` 形式的改写片段

#### Scenario: 显示名约束被校验

- **WHEN** app 配置写 `name = "   "`，或 `name` 含换行，或 `name` 超过 128 字符
- **THEN** 校验失败，错误信息指明显示名须为非空单行且不超过 128 字符

#### Scenario: 散装记录不是 app

- **WHEN** `app_dir/adhoc/agent.toml` 的 `[app]` 表写 `name = "采集代理"` 或 `id = "agent"`
- **THEN** 校验失败，错误信息说明散装记录不是 app、其元数据表只接受 `desc`

#### Scenario: 散装记录的描述

- **WHEN** `app_dir/adhoc/agent.toml` 写 `[app] desc = "本机采集代理"`
- **THEN** 校验通过，`ak ps` 中该程序行的 DESCRIPTION 列显示「本机采集代理」

### Requirement: 字段优先级

同一字段 SHALL 按以下优先级取值（从高到低）：`[program.*]` 显式字段 > app 配置 `[app]` 表（注册微调 flag 落点，部署人可手改）> daemon `[app-default]` > 内置默认。`priority` 为应用级字段，仅存在于 `[app]` 与 `[app-default]` 层；`restart`（取代既有 `autorestart` 与 `autostart` 两个旧字段）为程序级字段，可在 `[app]` 与 `[app-default]` 层作应用级默认值。`log` 表 SHALL 按表内字段逐个参与上述优先级合并，而不是整表替换：程序只声明 `log.max_size` 时，`log.keep` 仍从更高层未设置时回落到 `[app]`、`[app-default]` 与内置默认。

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
