# Spec Delta

## MODIFIED Requirements

### Requirement: 声明式编排（compose up）

`ak compose up [dir]` SHALL 以项目声明文件 `appkeeper.toml` 为唯一事实源，把其中声明的整组程序交由守护进程启动并注册（daemon-first，端点族与流式进度见 `control-plane` 能力规范）。

**文件与发现**：

- `appkeeper.toml` SHALL 为一份合法的 app 部署配置（字段域与校验见 `configuration` 能力）：`[app]` 表可选（承载组级默认值与应用名 `name`、说明 `desc`），`[program.<名>]` 表至少一个，未知字段 SHALL 被校验拒绝。本能力不为其新增任何配置字段。
- `dir` 缺省为 `.`；`compose up` SHALL 只在 `dir` 下寻找 `appkeeper.toml`，MUST NOT 向上级目录递归查找；找不到时 SHALL 以非零码报错并列出查找过的路径。`-f/--file <路径>` SHALL 显式指定声明文件，此时文件名不受限。
- 应用名 SHALL 按以下优先级确定：`--name` 显式给出时以其为准；否则取声明的 `[app] name`；两者皆无时取声明文件所在目录的目录名（stem）。应用名 SHALL 满足既有命名规则，保留字 `all` MUST 拒绝。声明了 `[app] name` 即固定身份：`--name` 只能与之一致，不一致 SHALL 在预览阶段以校验错误拒绝、零副作用（MUST NOT 停止或改写任何既有程序与注册记录）。未声明 `name` 的声明保持「名字属于调用现场」：同一份声明可以用不同 `--name` 部署多份。声明的 `desc`（`[app] desc` 与各 `[program.*] desc`）随声明原样进入注册记录。
- `compose up` SHALL 仅接受 `-f/--file`、`--name`、`--force`、`--json` 与 `-e/--env NAME=VALUE`（可重复）五类旗标；内容微调旗标（`--restart`、`--priority` 等）与描述旗标 `--desc`（说明只能写在声明里，出现在 `up` 之前或之后均同）MUST 以用法错误拒绝，MUST NOT 静默忽略——声明文件是唯一内容事实源。`up` 为 `ak compose` 的保留子命令词，MUST NOT 被当作 path 参与形态分派。
- 声明文本替换 SHALL 在解析前进行，取值来源为调用者显式传入的 `-e NAME=VALUE` 与三个声明内置变量：`CURDIR` 为声明文件所在目录的绝对路径；`PWD` 为运行 `ak` 时的进程工作目录的绝对路径；`USER` 为调用者用户名（unix 取 `USER` 或 `LOGNAME`，Windows 取 `USERNAME`）。内置值充当默认值，`-e` 显式传入的同名值 SHALL 覆盖内置值。替换作用于全部字段（`command`、`args`、`work_dir`、`env`、`desc` 等）。`${NAME:-default}` 在未传值时才用默认值。未传值且无默认值且非内置的 `${NAME}`、以及 `${program.<名>.<字段>}` 等运行期动作变量 SHALL 原样保留（交给 shell / 运行期替换层），MUST NOT 因未知而报错。`$$` SHALL 表示字面 `$`（`$${NAME}` 原样抵达程序）。名字须为环境变量形态（字母或 `_` 开头，仅字母数字与 `_`），否则以校验类错误拒绝。替换仅作用于本次调用的渲染，MUST NOT 持久化变量值（落盘的是替换后的快照）。
- `${USER}` SHALL 表示发起命令的调用者：MUST NOT 取守护进程服务账号，也 MUST NOT 取程序 `user` 字段指定的运行身份；运行环境未提供用户名时该变量不注入，按未传值规则原样保留。内置值随渲染冻结进注册记录：`${PWD}` / `${USER}` 随调用现场变化，同一 app 从不同工作目录或用户再次 up SHALL 因快照不同判定为有差异；`${CURDIR}` 随声明文件位置。

**渲染与落盘**：

- 渲染 SHALL 把相对路径以声明文件所在目录为基准重写为绝对路径后写入注册记录；`command` SHALL 沿用既有单行带参写法（按 shell 词法拆分为 argv、不经过 shell、与显式 `args` 互斥，见 `configuration` 能力），拆分后的首 token 为裸命令名时 SHALL 按提交方环境解析为绝对路径（与 run ad-hoc 的命令解析规则一致）。
- 注册记录 SHALL 为渲染快照的真实文件，落位于 `app_dir` 顶层 `<name>.toml`；MUST NOT 以链接指向 `appkeeper.toml`。声明文件与注册记录允许漂移，漂移收敛由下述撞名语义完成。

**执行流水线（daemon-first）**：

- 守护进程 SHALL 按 priority 与 depends_on 拓扑拉起全部声明的程序（落盘前 staging），逐个等待启动判定（`startsecs`、健康探测）通过；**全部通过后** SHALL 以占位 + 原子 rename 落盘注册记录。
- 任一程序启动判定失败时：SHALL 停止本轮已拉起的程序、清理全部占位残留（`app_dir` 无该注册文件或 pending 残留）、以非零码退出并指明失败的程序与原因。
- 拉起 SHALL 遵循守护启动同款规则：`restart=no` 的程序不拉起；`unless-stopped` 存在用户停止记录的程序保持停止并打印提示（`ak start <app> <程序>` 可拉起）。`compose up` MUST NOT 写入或清除用户停止记录。
- 守护进程离线时，CLI SHALL 依 `background-daemon` 能力的拉起协议隐式后台拉起守护进程后继续执行（与 `compose --apply` 同族），MUST NOT 以守护离线报错退出，MUST NOT 走离线直写路径。
- 进度 SHALL 按 `control-plane`「启动进度流式反馈」语义流式回传（逐程序事件），`--json` 输出机器可读流。

**同名撞名语义**（提交前 SHALL 先经预览比对，端点分类见 `control-plane`）：

- 分类 `identical`（渲染结果与注册记录逐字节相同）：一致且程序按策略在运行 → 无操作，提示后以退出码 0 退出，MUST NOT 触碰运行中的进程；有程序未在跑 → 按守护启动规则拉起（ensure-running），因用户停止记录未拉起的按上段提示。
- 分类 `needs-update`（存在同名 compose 记录且内容有差异）：交互式确认——CLI SHALL 在 TTY 上询问是否强制更新；答「是」（或提交带 `--force`）：停止该 app 既有程序 → 原子重写注册记录 → 按新配置拉起；答「否」：零改动、提示未做任何更改、以非零码退出。
- 分类 `adhoc-takeover`（同名记录位于 `app_dir/adhoc/`，为 run 产物）：走同一交互；确认后停止该程序、删除 adhoc 记录、落 compose 记录并按声明拉起（收编）。
- 分类 `external-refused`（同名记录为外部部署链接）：MUST 拒绝且不进交互，提示先执行 `ak remove <name>`；`--force` 也不放行。
- 交互不可用（非 TTY，如管道 / CI）：`needs-update` 与 `adhoc-takeover` SHALL 默认拒绝——零副作用、非零码退出、提示以 `--force` 显式跳过交互；`--force` 为交互「是」的直通版（行为等同确认后）。

#### Scenario: 全新声明注册并按序拉起

- **WHEN** 项目根有含 `web`（priority 10）与 `worker`（depends_on `web`）的 `appkeeper.toml`，执行 `ak compose up`
- **THEN** 守护进程先拉起 `web` 再拉起 `worker`，二者均过启动判定后 `app_dir/<目录名>.toml` 落盘，命令以 0 退出并打印逐程序结果

#### Scenario: 找不到声明文件

- **WHEN** 在没有 `appkeeper.toml` 的目录执行 `ak compose up`
- **THEN** 以非零码报错并列出查找过的路径，不联系守护进程、不产生任何注册产物

#### Scenario: 保留字与非法名拒绝

- **WHEN** 声明文件位于名为 `all` 的目录且未给 `--name`，或 `--name` 不满足命名规则，或声明的 `[app] name` 为 `all` 或不满足命名规则
- **THEN** 以校验错误拒绝，零副作用

#### Scenario: 内容微调旗标被拒绝

- **WHEN** 执行 `ak compose up --restart always`
- **THEN** 以用法错误（非零码）拒绝并说明 `up` 不接受内容微调旗标，配置内容只能改声明文件

#### Scenario: 显示名与描述旗标在 compose up 被拒绝

> 标题为既有场景锚点；独立的显示名已移除，描述旗标即 `--desc`。

- **WHEN** 执行 `ak compose up --desc "商城前台"`（`--desc` 出现在 `up` 之前或之后均同）
- **THEN** 以用法错误（退出码 2）拒绝并说明描述只能写在声明文件的 `[app]` 或 `[program.*]` 表里；不联系守护进程、不产生任何注册产物，该旗标 MUST NOT 被静默忽略

#### Scenario: compose up 的 --id 已移除

- **WHEN** 执行 `ak compose up --id shop`
- **THEN** 以退出码 2 报未知参数并提示 `--name`，不联系守护进程、不产生任何注册产物

#### Scenario: -e 替换声明占位符

- **WHEN** `appkeeper.toml` 中写有 `${PORT}`、`${MODE:-dev}` 与 `${HOME}`，执行 `ak compose up -e PORT=8080`
- **THEN** 注册记录中 `${PORT}` 渲染为 `8080`、`${MODE:-dev}` 渲染为 `dev`，而 `${HOME}` 原样保留（交给程序的 shell）；变量值不落盘

#### Scenario: 内置变量替换声明占位符

- **WHEN** 声明文件位于 `/opt/shop/appkeeper.toml`，同目录存在可执行文件 `debug/sebas`，声明写 `command = "${CURDIR}/debug/sebas"`、`work_dir = "${PWD}"` 与 `[program.sebas.env] OWNER = "${USER}"`，在 `/tmp` 执行 `ak compose up`
- **THEN** 注册记录中 `command` 的首 token 渲染为 `/opt/shop/debug/sebas`、`work_dir` 渲染为 `/tmp`、`OWNER` 渲染为调用者用户名；`${HOME}` 等其他未知变量仍原样保留

#### Scenario: -e 覆盖内置变量

- **WHEN** 声明写 `command = "${CURDIR}/bin/web"`，执行 `ak compose up -e CURDIR=/srv/other`
- **THEN** 注册记录中该命令渲染为 `/srv/other/bin/web`（显式传值优先于内置值）

#### Scenario: 内置变量可用 $$ 转义

- **WHEN** 声明写 `command = "sh -c 'echo $${USER}'"`，执行 `ak compose up`
- **THEN** 注册记录保留字面 `${USER}`，交给运行期 shell 展开（渲染期不替换）

#### Scenario: 单行 command 与相对路径渲染

- **WHEN** `appkeeper.toml` 位于 `/opt/shop/`，其中 `work_dir = "./data"`、`command = "python -m http.server 8000"`（未写 `args`）
- **THEN** 注册记录中 `work_dir` 渲染为 `/opt/shop/data`，`command` 为按提交方环境解析出的绝对路径、`args` 为 `["-m", "http.server", "8000"]`

#### Scenario: 同名一致且在运行为无操作

- **WHEN** 对已由 `compose up` 注册且全部程序按策略运行的 app，未改动声明文件再次执行 `ak compose up`
- **THEN** 提示无变化并以 0 退出，注册记录与进程均不变

#### Scenario: 同名一致但未运行则拉起

- **WHEN** 同名注册记录与渲染结果逐字节一致，但部分程序未在运行且无用户停止记录
- **THEN** 未运行的程序按守护启动规则被拉起，注册记录不被改写

#### Scenario: 用户停止记录被尊重

- **WHEN** 声明中某 `unless-stopped` 程序存在用户停止记录，执行 `ak compose up`
- **THEN** 该程序保持停止并打印提示，其余程序正常收敛，记录不被清除

#### Scenario: 有差异时交互确认更新

- **WHEN** 已注册的同名 app 与修改后的 `appkeeper.toml` 渲染结果有差异，TTY 上执行 `ak compose up` 并确认
- **THEN** 既有程序被停止、注册记录被原子重写、新配置按序拉起，命令以 0 退出

#### Scenario: 有差异时交互拒绝

- **WHEN** 同上场景但用户答「否」
- **THEN** 零改动（不写盘、不启停进程），提示未做任何更改，以非零码退出

#### Scenario: 非交互环境默认拒绝

- **WHEN** 在非 TTY 环境（管道/CI）对有差异的同名 app 执行 `ak compose up`
- **THEN** 零副作用拒绝并以非零码退出，错误信息提示加 `--force` 显式跳过交互；改用 `--force` 后行为等同交互确认「是」

#### Scenario: 收编 run 的 adhoc 记录

- **WHEN** 同名记录位于 `app_dir/adhoc/`（此前由 `ak run` 拉起），执行 `ak compose up` 并确认
- **THEN** 该程序被停止、adhoc 记录被删除、compose 记录落盘于顶层并按声明拉起

#### Scenario: 外部部署链接拒绝

- **WHEN** 同名注册为指向外部部署配置的链接，执行 `ak compose up`（含带 `--force`）
- **THEN** 拒绝并提示先 `ak remove <name>`，不进入交互，目标与进程均不变

#### Scenario: 启动失败零残留

- **WHEN** 声明中某程序在 `startsecs` 内退出导致启动判定失败
- **THEN** 本轮已拉起的程序被停止，`app_dir` 无该注册文件与占位残留，以非零码退出并指明失败的程序

#### Scenario: 守护离线隐式拉起

- **WHEN** 守护进程未运行时执行 `ak compose up`
- **THEN** CLI 后台拉起守护进程后继续完成注册与启动，不以离线报错退出

#### Scenario: 声明的 id 即默认名

> 标题为既有场景锚点；现行声明的键为 `name`。

- **WHEN** 声明文件位于 `/srv/shop-web-v2/` 且写 `[app] name = "shop-web"`，执行 `ak compose up`
- **THEN** 注册记录为 `app_dir/shop-web.toml`，记录内 `name = "shop-web"`

#### Scenario: --id 与声明的 id 不一致在预览阶段拒绝

> 标题为既有场景锚点；现行旗标为 `--name`，声明的键为 `name`。

- **WHEN** 同上声明，执行 `ak compose up --name shop`
- **THEN** 以非零码退出并指明声明 `shop-web` 与 `--name shop`；既有程序未被停止，注册记录未被改写

#### Scenario: 显示名与描述随声明进入记录

> 标题为既有场景锚点；独立的显示名已移除，说明（`desc`）随声明进入记录。

- **WHEN** 声明写 `[app] desc = "面向顾客的 Web 前端"`，其程序 `api` 另写 `[program.api] desc = "订单接口"`，执行 `ak compose up`
- **THEN** 注册记录原样含两处 `desc`，`ak ps` 中 `api` 行的 DESCRIPTION 列显示「订单接口」、其余程序行显示「面向顾客的 Web 前端」
