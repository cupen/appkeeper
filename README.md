# appkeeper

跨平台、应用层的轻量级进程守护工具。Rust 单二进制 + TOML 分层配置：
崩溃自动拉起、启动顺序与依赖、健康检查、日志轮转与跟随、本地控制面
（HTTP API + CLI）、可选内嵌 Web 控制台。

## 快速上手

```bash
ak daemon start                                       # 1. 启动守护进程（后台，就绪即返回）
ak run -- python -m http.server 8000                  # 2. 注册并启动散装程序（缺省名 python）
ak ps                                                 # 3. 查看状态
ak stop python/all                                    # 4. 停止整个 app
ak start python/all                                   # 5. 再启动
```

> `ak run` 只创建**散装程序**（不属于任何 app）：未给 `--name` 时取命令首
> token 的 stem 作基名，被占用则自动顺延为 `<基名>-N`；显式 `--name` 只接受
> 单个程序名（含 `/` 以退出码 2 拒绝）。管理面把单 token 视为程序名，整组
> 用 `<app>/all`，`all` 为保留字。

守护进程不依赖任何配置文件即可运行（内置默认值空启动）。生产部署建议
`ak config --init` 生成带注释的模板（内含 `restart = "always"`，开箱自动守护）。

## 命令速查

**守护进程（`ak daemon …`）**

| 命令 | 意图 |
| --- | --- |
| `ak daemon start` | 后台启动守护进程，就绪即返回 |
| `ak daemon start --foreground` | 前台运行（systemd / 调试用） |
| `ak daemon install [--start]` | 注册为系统服务（systemd unit / Windows 服务，需 root/管理员） |
| `ak daemon uninstall` | 注销系统服务 |
| `ak daemon shutdown` | 停止全部程序并退出守护进程（服务托管时被拒绝，见下） |

服务形态（`ak daemon install` 注册的 systemd unit / Windows 服务）要点：

- **停机走服务管理器**：`sudo systemctl stop ak` / `sc stop ak`。服务托管时
  `ak daemon shutdown` 会以 409 拒绝并提示对应命令——服务生命周期归管理器所有。
- **环境不继承登录 shell**：unit 内固定确定性 `PATH`；受管程序依赖 `HOME` 等
  变量时需在 app 配置的 `env` 里显式声明（如 `env = { HOME = "/var/lib/xx" }`）。
- **日志与持久状态分家**：`log_dir` 只放子进程日志（可随时清理/轮转）；
  `state_dir` 放持久状态（`unless-stopped` 的用户停止记录），未配置时服务形态
  由 unit 的 `StateDirectory` 提供（`/var/lib/appkeeper/<uid>`，停服/卸载不删），
  其余形态按 `STATE_DIRECTORY` → 平台 State 缺省推导，可显式配置覆盖。

**启停（`ak start` / `ak stop` / `ak restart`，统一目标文法 `<program> | <app>/<program> | <app>/all`）**

| 命令 | 意图 |
| --- | --- |
| `ak start <program>` | 启动一个程序（散装程序或全局唯一的 app 内程序，阻塞至启动判定完成） |
| `ak start <app>/<program>` | 只启动该 app 内的单个程序（等价旧双位置 `ak start <app> <program>`） |
| `ak start <app>/all` | 按依赖顺序启动整个 app 的全部程序（整组只写 `<app>/all`；裸 app 名不扇出） |
| `ak stop <program>` / `ak stop <app>/all` | 停止单个程序 / 整个 app（逆启动序） |
| `ak restart <program>` / `ak restart <app>/all` | 重启单个程序 / 整个 app |
| `ak start <program> --json` | 机器可读输出：`name / config_path / pid / status`（扇出时为数组） |

单 token 永远是程序名（`all` 为保留字）；只命中 app 名时返回未知程序并提示改用
`<app>/all`。`--app` 旗标已移除（传入即未知参数，退出码 2）。

**跑临时命令（`ak run`，仅 ad-hoc；守护离线一律退出码 3，不隐式拉起）**

| 命令 | 意图 |
| --- | --- |
| `ak run -- python -m http.server 8000` | 注册散装程序并立即启动（成功才落盘）；缺省名取 stem `python`，被占用则 `python-1`… |
| `ak run --name web -- python -m http.server 8000` | 显式命名散装程序 `web`（不排重；同名已注册回 409） |
| `ak run --cmd "python -m http.server 8000" --name web` | 等价的 `--cmd` 单字符串写法（`--` 与 `--cmd` 二选一） |
| `ak run --force --name web -- python -m http.server 9000` | 覆盖已注册的 `adhoc/web` 记录（有差异则重写并重启，无差异仅提示；顶层记录与链接仍拒绝） |
| `ak run … --json` | 机器可读输出：`name / config_path / pid / status / standalone / auto_named` |

`ak run` 只承载 ad-hoc 注册；启动/停止已注册的 app 或程序请用
`ak start|stop|restart <program> | <app>/<program> | <app>/all`。ad-hoc 形态可附加
`--name <程序名>`（可选）、`--desc <描述>`（可选）、
`--restart <no\|on-failure\|always\|unless-stopped>`、`--env K=V`、`--workdir`。

命名规则：未给 `--name` 时基名取命令首 token 的文件名 stem，基名空闲则直接
使用，被占用则顺延为 `<基名>-N`（N 取现有最大编号 + 1，不填中间空号）；
人类输出提示「自动命名：<最终名>（基名 <stem> 已被占用）」，`--json` 标记
`auto_named: true`。显式 `--name` 不排重，只接受单个程序名（`/`、空值、
保留字 `all` 及非法字符以退出码 2 拒绝）。

同名默认拒绝：程序名已注册（或在内存中）时，未带 `--force` 的 `ak run` 以
冲突错误退出（守护进程 409，不写盘、不启停任何进程）。带 `--force` 时逐字节
比较新旧配置：有差异则原子重写记录并停旧启新，无差异则输出「配置无修改，
不做任何动作」并以 0 退出。`--force` 不放行跨应用程序名冲突，也不覆盖指向
外部部署配置的注册记录。`--force` 只覆盖 `app_dir/adhoc/` 内的 run 产物：
同名记录位于 `app_dir` 顶层（compose 快照、脚手架生成文件或外部链接）时被
拒绝并提示先 `ak remove <名>` 或改用 `ak compose up`。

**日常控制**

| 命令 | 意图 |
| --- | --- |
| `ak ps` | 程序状态表（NAME/APP/STATE/PID/…/PENDING，守护离线退出 3） |
| `ak ps --all` | 含已注册未运行的 app 与散装程序；离线时降级为本地注册表清单（含 `run`/`compose` 来源标注，退出 0） |
| `ak ps --out json` | JSON 投影（等价 `GET /v1/status`，脚本消费） |
| `ak log <名…> [-f] [--tail N] [--stream out\|err\|both]` | 查看/跟随日志（多名时行首带 `[名]`） |
| `ak pid <名>` | 打印程序 pid |
| `ak signal <程序> USR1` | 投递白名单信号（unix） |
| `ak action <程序> <动作>` | 执行配置声明的自定义动作（CLI 透传动作退出码） |

`ps` 表格的 PENDING 列标记磁盘配置与运行定义存在待应用差异的程序（`changed` /
`new`），表格尾部追加 pending 摘要行（新增/移除的 app、daemon 级提示、检出错误）；
`ak apply` 后标记消失。散装程序不属于任何 app，APP 列显示 `-`；`ps --all` 的
ORIGIN 列按记录位置标注来源（`app_dir/adhoc/` → `run`，顶层 → `compose`）。
`pid`/`log`/`action`/`signal` 以程序名寻址——散装程序的程序名即记录名，单程序
app 的程序名与 app 名相同。

**注册与配置流转**

| 命令 | 意图 |
| --- | --- |
| `ak dev [目录] [-f 文件] [-e K=V]` | **本终端前台运行**：读同一份声明，以当前用户直接起子进程，无守护、不落盘；Ctrl+C/SIGTERM 逆序停止后以 130 退出（与 `compose up` 的注册托管相对） |
| `ak compose up [目录]` | **声明式一条命令**：读取 `<目录>/.appkeeper.toml`，整组注册并启动（见下「开发场景速览」） |
| `ak compose <目录\|.toml\|可执行>` | 注册 app：目录/配置→`app_dir` 链接；可执行→脚手架生成配置 |
| `ak compose … --apply` | 注册后立即生效（守护离线时自动后台拉起） |
| `ak remove <program>` | 移除散装程序记录（`app_dir/adhoc/<程序名>.toml`）：守护进程一次完成，**无需 apply**；要求该程序无 `running/starting/stopping/backoff` 状态（守护离线退出 3） |
| `ak remove <app>/all` | 注销整个 app（整组只写 `<app>/all`）；裸 app 名不隐式移除，app 内程序不支持单独 remove（改 compose 声明后 apply） |
| `ak config --reload` | 立即重扫配置，检出待应用变更（pending），**不触碰任何进程** |
| `ak apply [<target>] [--restart]` | 应用待应用变更；`<target>` = `<program>` / `<app>/<program>` / `<app>/all`（缺省全部，见下「两阶段」） |
| `ak validate [路径]` | 校验 daemon 配置 + 全部注册应用（或单个文件） |
| `ak config --init \| --set k=v \| --get k \| --delete k \| --edit \| --reload` | daemon 配置管理（本地动作 + 可选在线重载） |

**其他**：`ak shell [-e "ps"]` 交互式控制台（supervisorctl 风格，内置
`ps/start/stop/restart/log/pid/pending/apply/action/signal/shutdown/open` 词；
`start|stop|restart|apply|remove` 同样接受统一目标文法
`<program> | <app>/<program> | <app>/all`）。

CLI 退出码：`0` 成功、`1` 一般错误、`2` 配置/用法错误、`3` 守护进程不可达；
`ak dev` 另以 `130` 表示收到信号停机（单程序模式透传子进程退出码，设计上不出现 `3`）。

### `ak compose up`：声明式一条命令

在项目根放一份 `.appkeeper.toml`（就是普通的 app 配置：`[program.<名>]` 表
至少一个，`[app]` 表可选，未知字段拒绝），然后一条命令完成「声明 → 守护进程
启动 → 注册」：

```toml
[program.web]
command = "python -m http.server 8000"
restart = "always"
startsecs = 1.0

[program.worker]
command = "python worker.py"
restart = "always"
depends_on = ["web"]
```

```bash
ak compose up            # 当前目录；守护离线时自动后台拉起后继续
```

规则一览：

- **发现**：只在 `dir`（缺省 `.`）下找 `.appkeeper.toml`，**不向上级递归**；
  找不到即报错并列出查找路径。`-f/--file <路径>` 显式指定声明文件（文件名
  不受限，目录恰好叫 `up` 时用 `-f` 绕开保留字）。
- **命名**：app 名就是注册记录的文件名（缺省取声明文件所在目录名），
  `--name` 覆盖；声明文件里写 `[app] name` 时它必须与最终记录名一致，否则
  以用法错误拒绝。保留字 `all` 拒绝。描述（`[app] desc`）随声明文件生效，
  `up` 不提供 `--desc` 旗标。
- **旗标**：仅 `-f/--file`、`--name`、`--force`、`--json` 与可重复的
  `-e/--env NAME=VALUE` 五类（`compose <目录> --name/--desc` 路径形态另可写
  部署 `[app]`）。内容微调旗标（`--restart`、`--priority` 等）以用法错误
  拒绝——声明文件是唯一内容事实源。
- **占位符**：声明里可写 `${NAME}` 引用本次调用的变量，用
  `-e NAME=VALUE` 传值（可重复）：

  ```toml
  [program.web]
  command = "python -m http.server ${PORT:-8000}"
  ```

  ```bash
  ak compose up -e PORT=9090      # 落盘记录里就是 9090
  ```

  - `${NAME:-default}`：未传值时用默认值；`$$` 是字面 `$`
    （`$${NAME}` 原样留给程序）。
  - **未传值且无默认值的 `${NAME}` 原样保留**，交给程序的 shell 处理——所以
    既有声明里写 `${HOME}`、`${program.web.pid}`（运行期动作变量）不会因为
    引入了 `-e` 而失效。`-e` 只替换它被显式给到的名字。
  - 变量值只作用于本次调用，**不落盘**：记录里存的是替换后的快照；值变了
    再 up 就是一次普通的有差异更新。
- **执行**（daemon-first）：按 priority 与 depends_on 拉起全部声明的程序，
  逐个等启动判定通过后注册记录才落盘 `app_dir` 顶层；任一失败则停掉本轮已
  拉起的程序、清理占位，零残留非零退出。进度逐程序流式打印，`--json` 直通
  帧流。
- **同名撞名**：提交前守护进程先做无副作用预览比对。渲染结果与注册记录
  逐字节一致 → 无操作（未运行的按守护启动规则补拉起）；有差异或同名记录是
  `ak run` 的产物（`app_dir/adhoc/`）→ TTY 交互确认后停旧、重写、按新配置
  拉起（收编分支先删 adhoc 记录）；同名记录是外部部署链接 → 一律拒绝并提示
  先 `ak remove <名>`，`--force` 也不放行。
- **非交互形态**（管道 / CI）：需确认的分类默认拒绝——零副作用、非零退出、
  提示加 `--force`；`--force` 即交互答「是」的直通版。

### 注册表分区：顶层与 `adhoc/`

`app_dir` 按注册产物来源分区，从路径即可区分：`ak run` 的 ad-hoc 产物落
`app_dir/adhoc/<名>.toml`（真实文件），compose 家族（脚手架生成、
`compose up` 快照）与外部部署链接在顶层。应用名跨两区唯一；覆盖权限按位置
判定（`run --force` 只写 `adhoc/`，顶层只归 compose 家族，链接永不改写）；
`ak remove` 对两区内的本工具生成文件都连带删除。`ak ps --all` 表格与离线
清单按位置标注来源列（`compose` / `run`）。分区前已存在的顶层 run 生成
文件不迁移、照常工作（来源按位置标注为 `compose`）。

## 三个核心概念

- **两层模型**：daemon 全局唯一，持有注册目录 `app_dir`；**app** 是部署单元
  （部署目录里的 `appkeeper.toml`）；**program** 是被守护的子进程，名字跨全部
  应用全局唯一——任何面板直接用程序名寻址。
- **配置变更两阶段**：磁盘配置被修改（手改 / compose）→ 守护进程
  周期重扫，差异只记为 **pending**（绝不碰进程）→ `ak apply` 显式生效。
  `ak config --reload` 只是「立即重扫一次」。
- **移除是命令式的一步**：`ak remove <app>` 由守护进程原子执行——校验活态、
  删除注册记录、清理内存状态，当场收敛，不进入 pending、不需要 apply、
  也不停止任何程序（存在活态程序时直接拒绝）。手工删除注册文件或 app 内的
  程序定义则走两阶段，且 apply 会整批拒绝仍在运行/启动/停止中/退避的删除目标：
  先 `ak stop`，再 `ak apply`。
- **删除边界**：移除只动注册记录——脚手架生成在 `app_dir` 内的配置随记录删除；
  外部部署目录里的 `appkeeper.toml` 本体保留；日志文件一律不动。
- **restart 策略**（docker 字面量）：`no` / `on-failure` / `always` /
  `unless-stopped`。优先级 `[program.*]` > `[app]` > daemon `[app-default]` >
  内置默认 `no`。

## 开发场景速览

把本地开发栈（web / worker / 数据库…）写成一份 `.appkeeper.toml`，appkeeper
就是 dev 的一条命令：

```bash
ak compose up      # 守护进程离线时自动后台拉起，然后整组注册并按序启动
ak ps              # 随时看状态；ak log -f <程序> 跟日志
# …改完代码重新 up：声明有差异时 TTY 确认即停旧启新
```

- **防复活**：dev 栈不希望关掉后又自己爬起来——声明里用
  `restart = "unless-stopped"`（或 `no`），收工时 `ak stop <app>`。用户停止
  记录持久化在 `state_dir`、跨守护进程重启生效，之后无论 `compose up` 还是
  重启机器都不会复活它；想拉起时 `ak start <app> <程序>`。
- **Windows**：`compose up` 依赖守护进程在线，而后台拉起在 Windows 上建议
  先 `ak daemon start --foreground` 显式起守护（再开一个终端跑
  `compose up`）——关掉那个前台终端不影响后台守护；前台守护自身不响应
  SIGHUP 的既有语义不变。
- **Web 控制台**（可选，一次性配置）：
  `ak config --set webui.listen=127.0.0.1:9877 && ak config --reload` 热开启，
  然后用 `ak webui` 打开（auto token 自动引导；也可复制 `ak webui --print-url`
  的输出到目标浏览器）。建议本机回环绑定。

## 安装

发布产物在 [GitHub Releases](https://github.com/cupen/appkeeper/releases)，
按平台三选一（包内含 `ak`、`LICENSE`、`README.md`；musl 静态链接适合 alpine）：

| 平台 | 归档 |
| --- | --- |
| Linux musl（静态） | `ak-<version>-x86_64-unknown-linux-musl.tar.gz` |
| Linux glibc | `ak-<version>-x86_64-unknown-linux-gnu.tar.gz` |
| Windows | `ak-<version>-x86_64-pc-windows-msvc.zip` |

```bash
version=0.1.0; target=x86_64-unknown-linux-musl
curl -LO "https://github.com/cupen/appkeeper/releases/download/v${version}/ak-${version}-${target}.tar.gz"
curl -LO "https://github.com/cupen/appkeeper/releases/download/v${version}/SHA256SUMS"
sha256sum -c SHA256SUMS --ignore-missing && tar -xzf "ak-${version}-${target}.tar.gz"
```

源码构建：`cargo build --release`（产物 `target/release/ak`）。

## 配置

完整模板见 `conf/daemon.toml`、`conf/app.toml`，可运行示例见 `examples/`。

daemon 配置（缺省 Linux `/etc/appkeeper/daemon.toml`，Windows
`%ProgramData%\appkeeper\daemon.toml`——旧 `%APPDATA%` 路径缺失时自动回退兼容，
`-c` 可覆盖）：

```toml
[daemon]
log_dir = "/var/log/appkeeper"      # 缺省 /tmp/appkeeper/logs；必须绝对路径；只放子进程日志
state_dir = "/srv/appkeeper/state"  # 持久状态目录（unless-stopped 用户停止记录）；缺省按
                                    # STATE_DIRECTORY → 平台 State 缺省推导，独立于 log_dir
app_dir = "app.d"                   # 注册目录（相对 daemon 配置所在目录）
# socket = "tcp://127.0.0.1:7310"   # 缺省本地 IPC：/run/appkeeper/<uid>/ak.sock
# auth_token = "<随机串>"           # 仅 tcp:// 形态必配，路径形态拒绝

[app-default]
restart = "always"                  # 全体应用的默认策略
```

app 配置（部署目录 `appkeeper.toml`，`ak compose <目录>` 注册）：

```toml
[app]
name = "demo"                       # 可选；声明时必须等于注册记录文件名（缺省取目录名）
desc = "面向内部的服务，可多行"     # 展示用：ps 的 DESCRIPTION 列、控制台概览

[program.api]                       # 键即程序名；绝大多数字段可省略
command = "python -m http.server 8000"       # 词法拆分直 spawn，不经 shell
desc = "订单接口"                   # 可选；程序级展示文本，优先于 app 的 desc
restart = "on-failure"
depends_on = ["db"]                 # 依赖编排；可跨应用（程序名全局唯一）
health_check = "http://127.0.0.1:8000/health"  # http(s):// | tcp://host:port | exec 命令
```

`[app]` 的 `name` 是身份：**寻址、链接、路由与全部操作一律用 app 名（即注册
记录的文件名）**；`desc` 只用于展示，可多行（≤2048 字符）。程序级 `desc`
只影响展示，不参与定义哈希。`[app] description` 与 `[app] id` 已移除，见文末
迁移说明。CLI 注册旗标对应关系：`compose --name/--desc` 写 `name`/`desc`；
`compose up` 只有 `--name`（`desc` 随声明文件生效）；`run` 只有 `--name/--desc`
（散装记录的 `--desc` 写进 `[program.<名>]`）。

### 进程沙箱（Linux，可选）

`[program.<名>]` 可声明 `sandbox` 表，用 Linux 内核能力限制该程序及其派生进程。
省略该表或写 `sandbox = {}` 与不声明完全一致；`cpu`、`mem`、`file` 三个字段彼此
独立，省略任一字段即不施加对应限制：

```toml
[program.api]
command = "/opt/app/api-server"
sandbox = {
  cpu = 1.5,                 # CPU 核数（可为小数），整棵进程树合计
  mem = "512MB",             # 内存上限（KB/MB/GB，1024 进制），整棵进程树合计
  file = ["/opt/app:r", "/srv/api/data:rw"],
}
```

`file` 一旦出现即为白名单：`r` 允许读取、列目录与执行；`rw` 在 `r` 之上允许
创建、修改、删除、重命名与截断。子目录的更宽权限覆盖祖先目录；同一路径重复
声明以 `rw` 为准。`file = []` 拒绝全部文件访问（不是“不限制”）。`work_dir`、
`/tmp`、动态加载器与 libc 目录都不会被隐式放行。动态链接程序通常至少需要：

```toml
sandbox = { file = ["/opt/app:r", "/srv/api/data:rw", "/usr:r", "/lib:r", "/lib64:r"] }
```

（仅示例：按发行版与部署实际路径调整；遗漏加载器会让程序在 exec 阶段失败。）

`cpu`/`mem` 经 cgroup v2 施加。内核的「no internal process」约束不允许装着进程的
cgroup 再向下分发控制器，也不允许进程迁入已分发的 cgroup，所以 daemon 自己的
cgroup 永远拿不到 `cpu.max`/`memory.max`——`Delegate=` 只改变 unit 自身看到的控制器，
改变不了这一点。因此 appkeeper 不把叶子组挂在 daemon 自身 cgroup 下，而是从 daemon
cgroup 的父级起逐级向上，取第一个同时满足三条的祖先：

1. `cgroup.procs` 为空（没有成员进程）；
2. `cgroup.subtree_control` 已含 `cpu` 与 `memory`；
3. 允许 appkeeper 在其下创建子组。

在该祖先下创建或复用名为 `ak-sandbox` 的分支，在分支的 `cgroup.subtree_control`
中幂等启用 `+cpu +memory`，本次运行的叶子组挂在分支下。appkeeper 只写这个自建分支
及其叶子组；任何祖先的 `cgroup.subtree_control` 与 `cgroup.procs` 都只读，**不会**
自动 sudo、修改 systemd 配置，也不移动 daemon。`Delegate=cpu memory` 不再是必需
条件（已按旧说明配置的部署无需改动，该指令可以保留也可以移除）。

常见落点：系统服务为 `system.slice/ak-sandbox`；用户级 daemon 为
`user@<uid>.service/ak-sandbox`（logind 为用户 service 委派 `cpu memory pids`）。
`app.slice` 等 systemd 自建 slice 对 `cpu` 是按需启用的，规则会自然跳过它们。
没有任何祖先合格时，程序在 exec 前拒绝启动，错误从近到远逐级给出路径与原因
（有成员进程 / 缺 `+cpu +memory` 并列出现有控制器 / 不可写）。

（实际可用性取决于发行版与 systemd 版本；无法应用时启动会失败并指出缺失的控制器
与路径。）任何已声明的限制无法完整应用时，程序在 exec 前拒绝启动并报出原因，不会
以部分隔离或无隔离状态继续运行。

`sandbox` 仅支持 Linux：其他平台（包括空表 `{}`）在校验阶段即被拒绝。首期不做
网络隔离；它只降低**可信程序**的意外影响面，不承诺防御主动逃逸，也不覆盖已继承
的文件描述符、`chmod`/`chown` 等元数据操作或符号链接替换。沙箱配置参与程序定义
哈希，经 `ak apply` 停旧启新生效。

### 自定义动作

在程序表下声明，经平台 shell 执行（与程序 `command` 的不经 shell 有意分叉），
支持 `${program.<名>.pid}` 等变量替换、`timeout`、同名互斥：

```toml
[program.api.action.flush]
command = "curl -fsS http://127.0.0.1:8000/flush?pid=${program.api.pid}"
```

Web 控制台里，声明的动作有两处入口，共用一个内联确认步骤（显示动作名与将执行的
命令，确认后才提交；取消 / Esc / 浮层外点击不执行）：

- **操作菜单**：程序行尾 `⋯` 与右键打开的同一个菜单里，内置的启动 / 停止 / 重启
  之后以分隔线隔开、按名称排序列出（中性文字色，不借用动作色）。
- **进程详情页**：「自定义动作」区常驻列出每个动作的名称、命令与超时，点击直接
  进入同一确认步骤。未声明动作的程序不渲染该区。

动作同步执行到完成或超时；结束后由全局结果面板呈现 `程序.动作`、退出结果
（成功 / 失败 / 超时）、耗时与输出尾部（等宽、可复制）。面板跨路由保留，逐项关闭；
同一程序同一动作运行中再次触发只给一行提示，不重复执行。控制面的投影携带
`actions`（`name` / `command` / `timeout`，按名排序）与结构化退出信息
（`last_exit_code`、`last_exit_signal`、`last_exit_duration_secs`、`last_exit_error`，
`last_exit` 保留），`/v1` 与 `/api` 的动作端点走同一个执行函数。

### Web 控制台（可选）

daemon 配置存在 `[webui]` 段即开启（缺省关闭）：

```bash
ak config --set webui.listen=127.0.0.1:9877          # 写入即配置
ak config --reload                                    # 守护在线时热开启
ak webui                                              # 打开浏览器（自动携带引导 token；经 sudo 调用时在调用者的桌面打开）
ak webui --print-url                                  # 只打印完整 URL（含 token），便于复制到别的机器
ak config --set webui.auth_token="$(openssl rand -hex 24)" && ak config --reload   # 改用固定 token
ak config --delete webui                              # 删段 = 关闭
```

`webui.auth_token` 的生效值缺省是保留字 `auto`：守护进程每次启动随机生成 token
（仅存内存，不落盘、不写日志），`ak webui` 打开 `http://127.0.0.1:9877/?token=…`
并把该完整地址打印出来（终端可直接点击，自动打开失败时也能手动进入），
前端换票后立即从地址栏移除 token 并存入浏览器本地存储，用于会话过期后的静默续票。
控制台不存在免鉴权模式；固定 token 模式下 URL 不带 token，由页面凭据门输入。
`ak webui` 守护离线时退出 3、控制台未启用/未伺服时退出 1 并给出修复命令。

控制台的 App 概况页提供「移除应用」操作（需确认）：与 `ak remove` 走同一个
`POST /api/apps/<app>/remove`，活态冲突时页面保留并展示阻塞原因，成功后提示
无需 apply，侧栏与当前视图随 `/ws` 推送自动收敛。

## 控制面与远程管理

控制面是控制端点上的标准 HTTP/1.1 JSON API（`/v1/*`），端点两种形态同一时刻
只取其一：缺省**本地 IPC**（unix socket `0600` + uid 目录 `0700`，Windows
命名管道 DACL——身份由 OS 属主给出，无应用层凭据）；或显式
`socket = "tcp://host:port"`（除 `/v1/health` 外全部要求
`Authorization: Bearer <auth_token>`，仅建议用于受信网络 / SSH 隧道）。

远程机器操作只需一份指向 `tcp://` 的配置：`ak -c <配置> ps`。排障可直接
`curl --unix-socket /run/appkeeper/$(id -u)/ak.sock http://localhost/v1/status`。

移除应用由 `POST /v1/apps/<app>/remove`（控制台用同构的
`POST /api/apps/<app>/remove`）承载：`200` 返回
`{app, config_path, deleted_file, kept_config, programs, applied, result}`；
未知 app 为 `404`，存在活态程序为 `409`（消息列出 `program (state)` 与
`ak stop <app>` 提示），注册记录删除失败为 `500`。手工删除注册文件后
`POST /v1/apply` 在范围内存在活态删除目标时同样返回 `409`，且整批不执行。

## 升级速览（历史 BREAKING 摘要）

- **BREAKING（名称与描述统一）**：app 与散装程序都只有 `name`（身份 = 注册
  记录的文件名）与 `desc`（仅展示）。`[app] id` 已移除（报错给出 `name`
  改写片段）；`[app] name` 回归身份，必须等于记录文件名，展示名请写 `desc`；
  `[app] description` 改为 `desc`（旧键报错给出改写片段）；`[app-default]`
  不接受 `desc`。`compose` 的标识旗标由 `--id` 改为 `--name`，描述用
  `--desc`；`compose up` 接受 `--name`，`--desc` / `--id` 以退出码 2 拒绝；
  `run` 的 `--id` 改为 `--name`（`--desc` 写进散装记录的 `[program.<名>]`）。
  投影移除 `app_name`、新增 `program_desc`；`ps` 与控制台的 APP 列直接展示
  app 名，描述取程序 `desc`，否则取 app `desc`。脚本迁移：命名/标识参数一律
  换成 `--name`，描述换成 `--desc`；原先用于展示的 `[app] name = ...` 改写为
  `desc = ...`，原 `id` 值改写成与记录文件名一致的 `name`（或直接删掉该键，
  身份由记录文件名决定）。回滚二进制时须同时把配置改回旧键。
- Web 控制台不再有免鉴权模式：`[webui]` 未写 `auth_token` 时按保留值 `auto`
  在启动时随机生成 token，`/api/*` 与 `/ws` 一律要求凭据。升级后旧书签会落到
  凭据门，执行一次 `ak webui` 即可进入（`ak validate` 不再对无 token 的
  `[webui]` 段告警）。固定 token 配置不需要迁移。
- 旧动词已删（无别名）：`service install/uninstall` → `ak daemon install/uninstall`；
  `status`/`list` → `ak ps` / `ak ps --all`（`status --json` → `ps --out json`）；
  `shutdown` → `ak daemon shutdown`；`add` → `ak compose`。
- 启动面收敛到 `start|stop|restart <program> | <app>/<program> | <app>/all`：
  `ak run <name>` → `ak start <program>`；单 token 恒为程序名，整组只写
  `<app>/all`（裸 app 名报未知程序并提示）。`--app` 旗标已移除：`run` 的命名
  参数为 `--name <程序名>`（只接受单程序名，`app/program` 复合名以退出码 2
  拒绝）；`ak start|stop|restart|apply|remove` 改为位置目标参数。`ak run` 只
  创建散装程序（`app_dir/adhoc/`），不再有 app 维度。
- 顶层 `reload` 已删：`ak reload` → `ak config --reload`（可与 `--set` /
  `--delete` / `--edit` 组合，`--get`/`--init` 组合为用法错误）。
- 已装机 systemd unit 必须重新生成：`sudo ak daemon install --force --now`，
  以获得硬化键（`KillMode=mixed`、确定性 `Environment=PATH`、开机等网络就绪、
  `StartLimit*` 启动失败上限）与 `StateDirectory=appkeeper/<uid>`（持久状态目录
  `/var/lib/appkeeper/<uid>`；`<uid>` 为安装期按 `--user` 解析的运行账号字面
  uid，root 服务为 0——systemd 的 `%U` 在 system unit 中恒展开为 0，故不可用）。
- 用户停止记录（`unless-stopped`）已从 `<log_dir>/state.json` 迁到持久状态目录
  （生效 `state_dir`）：守护进程首次启动自动一次性迁移（目标已有记录不覆盖、
  失败仅告警），之后改动或清理 `log_dir` 不再影响记录；未显式配置 `state_dir`
  时按 `STATE_DIRECTORY` → 平台 State 缺省推导（非 root 为
  `~/.local/state/appkeeper`），建议显式配置以免依赖登录环境。
- Windows 配置默认路径迁移：`%APPDATA%\appkeeper\daemon.toml` →
  `%ProgramData%\appkeeper\daemon.toml`（机器级，服务账号可读）；新路径不存在
  而旧路径存在时自动回退读旧路径，`daemon install` 会输出迁移提示（含 `-c`
  用法）。
- `[daemon]` 死键 `host`/`port` 被校验拒绝（端点由 `socket` 表达）；
  `auth_token` 仅 `tcp://` 形态合法。
- `app_dir` 默认名 `apps` → `app.d`；`startsecs` 默认 1.0s → 3.0s（可显式声明覆盖）。
- `run` ad-hoc 全形态 daemon-first：离线退出 3；先启动成功再落盘（失败不留残留）。
  同名重复提交改为默认拒绝（409，零副作用）；需显式 `--force` 覆盖，无差异时为空操作
  （输出「配置无修改，不做任何动作」并以 0 退出，不再隐式再生/重启）。
- 注册表分区（BREAKING）：`app_dir/adhoc/` 为 run 产物专属区域，新 run 记录
  落该区（无需迁移动作）；`run --force` 不再覆盖 `app_dir` 顶层的记录
  （compose 快照、脚手架生成文件、外部链接）——报错提示先 `ak remove <名>`
  或改用 `ak compose up`。顶层既有 run 生成文件不迁移、照常工作。回滚旧版
  二进制前，把仍需要的 `adhoc/<名>.toml` 移回顶层（run 产物可由命令重建）。
- 新增 `ak compose up [目录]`：`.appkeeper.toml` 声明 → 一条命令注册并启动
  （daemon-first，守护离线自动后台拉起；同名差异 TTY 确认、非交互以
  `--force` 直通）。`up` 为 `ak compose` 的保留第一参数；`-e NAME=VALUE`
  为声明里的 `${NAME}` / `${NAME:-默认}` 占位符传值（未传值的名字原样留给
  shell，值不落盘）。
- v0.1 单文件配置：`ak compose <旧文件>` 自动识别转换。
- 标识符（app/程序/动作名）仅允许 `[A-Za-z0-9_-]`。
- `ak remove <app>` 不再是本地直删 + 事后 sync：改为守护进程执行的原子动作
  （活态程序拒绝、成功即收敛、不产生 pending）；守护离线退出 3，不做本地删除。
  旧流程「`ak remove` 后 `ak apply`」不再需要。

## 开发

```bash
cargo test                                    # 单测（状态机用真实子进程）
cargo run -p xtask -- e2e --no-browser        # 跨进程验收（真实 daemon + CLI + HTTP）
scripts/docker-test.sh                        # Docker 一次性全量验收（含 webui 三连）
appkeeper-bench --case firehose --duration 10 # 性能基准（firehose/rotation/fanout/drip）
```

Web 控制台（`webui/`，pnpm + Vite + TypeScript + Lit）：`pnpm dev` 起热更新
（:5273，代理到后端 :9877）；前端改动后必须
`pnpm exec tsc --noEmit && pnpm test && pnpm build` 再 `cargo build`。
Ansible 部署见 [.ansible/README.md](.ansible/README.md)。

平台差异要点：Windows 优雅停止等价 TerminateProcess（Job Object 兜底清树）；
`signal` 仅 unix；Windows 无符号链接权限时注册降级为硬链接（`sed -i` 式编辑会
断链，重跑 `ak compose .` 刷新）；`/etc/appkeeper` 需 root 写权限（非 root 用
`-c` 指向用户级配置）。

权威规范按能力存放在 [openspec/specs/](openspec/specs/)（术语表 glossary、
配置 configuration、控制面 control-plane、配置应用 apply-workflow、注册表
app-registry、进程管理 process-management、动作 actions、Web 控制台
webui-api / webui-ui 等），进行中的变更提案见 [openspec/changes/](openspec/changes/)。
