# appkeeper

appkeeper 是一个简单易用、对开发者友好的轻量级守护进程：开机启动、自动拉起、 
健康检查、日志管理。既能托管生产环境，也能托管开发环境——`ak dev`
直接跑 `appkeeper.toml` 声明的进程，不依赖守护进程。

已提供 CLI、HTTP API 与可选的 Web 控制台；Linux / Windows 均可运行。

## 安装

```bash
version=0.1.0; target=x86_64-unknown-linux-gnu   # musl 静态换 x86_64-unknown-linux-musl，Windows 换 x86_64-pc-windows-msvc
curl -LO "https://github.com/cupen/appkeeper/releases/download/v${version}/ak-${version}-${target}.tar.gz"
curl -LO "https://github.com/cupen/appkeeper/releases/download/v${version}/SHA256SUMS"
sha256sum -c SHA256SUMS --ignore-missing && tar -xzf "ak-${version}-${target}.tar.gz"
```

源码构建：`cargo build --release`（产物 `target/release/ak`）。

## 快速上手

**管理生产环境**：先启动守护进程，再把程序交给它托管。

```bash
# 1. 注册并启动守护进程
ak daemon install --start   

# 2. 注册并启动 App（--name 给它起个好认的名字）
ak run --name site1 -- python -m http.server 8000

# 3. 日常管理
ak ps                  # 查看状态
ak log -f site1        # 跟随日志
ak stop site1          # 停止
ak start site1         # 再启动
```

**管理开发环境**：`ak dev` 前台运行整组声明，不依赖守护进程，
Ctrl+C 一键全部停止：

```bash
ak dev -f appkeeper.toml
```

生产部署建议 `ak config --init` 生成带注释的模板（内含
`restart = "always"`，开箱自动守护）。

## 命令速查

### 守护进程

| 命令 | 说明 |
| --- | --- |
| `ak daemon start` | 后台启动守护进程，就绪即返回 |
| `ak daemon start --foreground` | 前台运行（systemd / 调试用） |
| `ak daemon install` / `uninstall` | 注册 / 注销系统服务（需 root/管理员） |
| `ak daemon shutdown` | 停止全部程序并退出；服务托管时以 409 拒绝——停机走 `systemctl stop ak` / `sc stop ak` |

> 服务形态的 unit 内固定确定性 `PATH`：受管程序依赖 `HOME` 等变量时，在 app
> 配置的 `env` 里显式声明。

### 控制端

目标文法统一为 `<program> | <app>/<program> | <app>/all`：单 token 永远是
程序名（`all` 为保留字），整组 app 写 `<app>/all`。

**启停与观察**

| 命令 | 说明 |
| --- | --- |
| `ak start <目标>` | 启动；整组按依赖顺序，阻塞至启动判定完成 |
| `ak stop / restart <目标>` | 停止 / 重启；整组按启动逆序 |
| `ak ps [--all] [--out json]` | 状态表（离线退出 3）；PENDING 列 = 待 `ak apply` 的配置差异 |
| `ak log <名…> [-f] [--tail N]` | 查看 / 跟随日志（多名时行首带 `[名]`） |
| `ak pid / signal / action <名> …` | 打印 pid、投递白名单信号（unix）、执行自定义动作 |

**注册与流转**

| 命令 | 说明 |
| --- | --- |
| `ak run -- <命令…>` | 注册并启动散装程序（成功才落盘）；缺省名取命令首 token 的 stem，被占用则顺延 `python-1`…；也可 `--cmd "…"` 单字符串 |
| `ak run --force --name web -- …` | 覆盖同名散装记录：逐字节比对，有差异停旧启新，无差异空操作退出 0 |
| `ak compose up [目录]` | 按 `appkeeper.toml` 整组注册并启动（声明式，见下节） |
| `ak compose <目录 \| .toml \| 可执行> [--apply]` | 仅注册：目录/配置 → 链接，可执行 → 脚手架生成配置；`--apply` 立即生效 |
| `ak remove <program> \| <app>/all` | 移除记录：守护进程原子完成，无需 apply；活态程序拒绝 |
| `ak apply [<目标>] [--restart]` | 应用 pending 变更（缺省全部） |
| `ak config --reload` | 立即重扫配置、检出 pending，不触碰任何进程 |
| `ak validate [路径]` | 校验 daemon 配置与全部注册应用 |

`ak run` 可附加 `--name`、`--desc`、`--restart <策略>`、`--env K=V`、
`--workdir`；同名已注册且未带 `--force` 时回 409，零副作用。daemon 配置
管理用 `ak config --init | --set k=v | --get | --delete | --edit`；`ak shell`
是 supervisorctl 风格的交互式控制台。

**Web 控制台**

```bash
ak config --set webui.listen=127.0.0.1:9877 && ak config --reload   # 一次性开启（热生效）
ak webui               # 自动打开浏览器：URL 自带引导 token，进入后即从地址栏移除
ak webui --print-url   # 只打印完整 URL，复制到别的机器用
```

固定 token 等配置见 [doc/webui.md](doc/webui.md)；建议本机回环绑定。

**远程管理**：一份指向 `tcp://` 的配置即可操作远程机器（`ak -c <配置> ps`），
见「控制面与远程管理」。

### 开发模式

```bash
ak dev -f appkeeper.toml    # 本终端前台跑起整组声明，无守护（默认不写日志文件）
ak dev -e PORT=8080         # 给声明里的 ${PORT} 占位符传值
ak dev --no-open            # 启动控制台但不自动打开浏览器（URL 仍会打印）
ak dev --no-webui           # 不启动控制台：无监听、无 URL、不打开浏览器
ak dev -v                   # 打开内部生命周期日志（info：启动 PID、重试、退出）
ak dev -vv                  # 追加 debug：解析后的 command / args / work_dir
```

声明里另可用 `${CURDIR}`（声明文件所在目录）、`${PWD}`（运行 `ak` 时的进程
工作目录）、`${USER}`（调用者用户名）三个内置变量，与 `ak compose up` 同规则
——内置值作默认，`-e` 同名覆盖，`$${USER}` 留给程序运行期展开。

快速启动和管理开发环境的进程：以当前用户直接起子进程，多程序按
priority / depends_on 拓扑启动、stdout/stderr 行首带 `[名]`；Ctrl+C / SIGTERM
逆序停止后以 130 退出（单程序透传子进程的退出码）。要交给守护进程托管时用
`ak compose up`——两者读同一份声明。

子进程输出始终经日志泵采集并实时回显到当前终端：单程序按 `ak dev` 自身的
stdin+stdout 是否都是终端选择形态——都是终端时子进程运行在 pty 中（独立
session/进程组，子进程的 stdin/stdout 都是 TTY，`ak dev` 把自身终端设为非规范
无回显并保留 `ISIG`，转发 stdin 字节与窗口尺寸/SIGWINCH，退出或错误路径恢复
termios）；否则 stdin 继承、stdout/stderr 走管道（子进程 `isatty=false`）。
单程序输出原样回显原始字节（不加前缀，即时可见半行），多程序逐行加 `[名] `
前缀；采集到的行同时进入内存环形缓冲供控制台查看（见下）。`--no-webui` 只
关闭控制台，不改变单程序 pty/管道形态；多程序始终是管道 + 前缀 + 独立进程组。
程序没起来时也无需任何旗标：失败转移行会带上原因，例如
`[api] restarting (spawn error: No such file or directory (os error 2))`、
`[api] restarting (exit code 3)`，进入 fatal 时同样附带最后一次原因。

`-v` / `-vv` 只打开 appkeeper 自身的内部日志：`-v` 为 info（启动 PID、重试、
退出原因），`-vv` 为 debug（附解析后的 command / args / work_dir，不打印
env 以免泄露凭据）。已设置 `RUST_LOG` 时总是启用日志，且 `RUST_LOG` 的过滤串
优先于 `-v`。`-v` 不会把 `RUST_LOG` 写进进程环境（子进程不受影响），也不写
日志文件；程序日志文件只由 `log.file` 开关决定（见下）。

`ak dev` 与守护进程复用同一个 Supervisor（同一状态机、命令队列、健康检查与
控制面投影），差异只是一张宿主策略表：dev 全程内存运行，不扫注册目录，不写
`state_dir` / `state.json`，也不触碰守护的 `log_dir`；程序日志默认不落盘，
只有声明 `log.file = true` 时才写声明目录下的 `.appkeeper/logs/`。程序全部
进入终态（停止/退出/故障，不再按 restart 策略拉起）后 dev 结束并给出退出码，
不像守护那样常驻。

**内嵌 Web 控制台**（默认开启）：在 `127.0.0.1` 的系统分配端口上伺服与守护
相同的路由，token 每次运行随机、仅存内存；启动后先把完整 URL 打印到当前终端
的 stderr（`ak: dev webui: http://127.0.0.1:<port>/?token=...`），再尝试打开
浏览器（失败只告警，不影响运行与退出码）。无图形会话（`DISPLAY` /
`WAYLAND_DISPLAY` 均未设置）时不打开浏览器，并在 URL 行之后给出一行
`ak: warning:` 说明原因。`--no-open` 保留 URL 但不打开浏览器；
`--no-webui` 完全关闭控制台。控制台保留单程序启停/重启、列表行快捷操作
与声明动作（结果显示在动作结果面板）；dev 没有注册表与暂存变更，因此移除
应用/散装程序、pending 提示与 apply 入口不可用（页面也不展示），顶部显示
`DEV` 标识。

**程序日志**：`ak dev` 为每个程序的 stdout 与 stderr（pty 单程序合并为 `out` 流）
共享一份有界内存日志缓冲，按日志文本的 UTF-8 字节计数，默认上限 2MB，可由声明
里的 `log.buffer_size`（或 `-c` 的 `[app-default] log.buffer_size`）覆盖；超限时
淘汰最旧整行，单行超限只保留行首合法 UTF-8 前缀。控制台的进程详情可查看历史
tail 并 follow 新行，与是否落盘无关；缓冲跨程序重启累积，随 `ak dev` 退出即
清空。`log.file` 开关默认 `false`（不创建、不写入任何日志文件，轮转键可存在但
不生效）；声明或 `[app-default]` 设 `log.file = true` 时写入
`{声明文件所在目录}/.appkeeper/logs/{name}.out.log` 与 `.err.log`，按
`log.max_size` / `log.keep` 轮转（如 `.1.gz`），且不触碰守护的 `log_dir`。

**进程树与信号**：每个程序（含单程序）都有独立进程组（pty 单程序为新
session/进程组）。停止时先对整组发 SIGTERM，等待直接子进程回收且整组为空
（预算 `stop_timeout`），超时再对整组 SIGKILL 并等待清空（封顶 5s）；自然退出
后也会清理残留后代。`ak dev` 收到 SIGINT/SIGQUIT 时先把信号转发给活着的程序
组，再经逆序整树停止并最终以 130 退出。`--no-webui` 不伺服控制台，但不改变
单程序的 pty/管道形态与上述进程树语义。
声明动作的输出不进程序日志：完整结果在控制台的动作结果面板查看，终端侧仅在带
`-v` / `RUST_LOG` 时能看到内部生命周期日志。

**动作与控制的边界**：dev 不启动控制面（没有守护 socket），动作脚本里不得
依赖 `ak` 控制命令（如 `ak restart`）；需要「构建后重启」时，执行 build 动作
后在控制台点重启即可（两者走同一条重启路径）。

**幂等与依赖**：重复停止一个已停止的程序是无副作用的幂等操作；显式的单程序
`start` 直接启动，不受 `depends_on` 依赖门（等待依赖健康）限制，便于单独重启
某一个程序。

CLI 退出码：`0` 成功、`1` 一般错误、`2` 配置/用法错误、`3` 守护进程不可达。

连不上守护（退出码 `3`）时，提示会说明原因：缺省端点按当前用户 uid 推导
（`/run/appkeeper/<uid>/ak.sock`），本机若有其他用户的端点目录会列出其属主与路径
（当前用户无权连接），端点文件在但无人监听则按陈旧端点提示；诊断只读元数据，
不会连接他人端点、不会拉起守护、不会自动改连或提权。

### `ak compose up`：声明式一条命令

声明文件就是普通的 app 配置（`appkeeper.toml`，见下文「配置」），一条命令
整组注册并按依赖顺序启动：

```bash
ak compose up                   # 当前目录；守护离线时自动后台拉起后继续
ak compose up ~/proj/web        # 指定目录
ak compose up -e PORT=9090      # 给声明里的 ${PORT} 占位符传值
ak compose up -e CURDIR=/srv/other  # 覆盖内置的 ${CURDIR}（缺省取声明目录）
ak compose up --force           # 有差异时跳过确认，直接停旧启新
```

声明里可用的占位符包括 `-e` 显式值与 `${CURDIR}` / `${PWD}` / `${USER}`
三个内置变量（`-e` 同名覆盖，`$$` 转义；取值规则见
[doc/compose-up.md](doc/compose-up.md)）。

完整规则见 [doc/compose-up.md](doc/compose-up.md)。

## 三个核心概念

- **daemon**：后台守护进程，持有注册目录 `app_dir`。
- **app**：部署单元，一份 `appkeeper.toml` 声明的一组程序。
- **program**：被守护的子进程；名字全局唯一，任何命令直接用程序名寻址。

## 开发场景速览

把本地开发栈（web / worker / 数据库…）写成一份 `appkeeper.toml`，appkeeper
就是 dev 的一条命令：

```bash
ak compose up      # 守护进程离线时自动后台拉起，然后整组注册并按序启动
ak ps              # 随时看状态；ak log -f <程序> 跟日志
# …改完代码重新 up：声明有差异时 TTY 确认即停旧启新
```

## 配置

完整模板见 `conf/daemon.toml`、`conf/app.toml`，可运行示例见 `examples/`。

daemon 配置（缺省 Linux `/etc/appkeeper/daemon.toml`，Windows
`%ProgramData%\appkeeper\daemon.toml`，`-c` 可覆盖）：

```toml
[daemon]
log_dir = "/var/log/appkeeper"      # 缺省 /tmp/appkeeper/logs；必须绝对路径；只放子进程日志
state_dir = "/srv/appkeeper/state"  # 持久状态目录（unless-stopped 用户停止记录）；缺省按
                                    # STATE_DIRECTORY → 平台 State 缺省推导，独立于 log_dir
app_dir = "app.d"                   # 注册目录（相对 daemon 配置所在目录）
# socket = "tcp://127.0.0.1:7310"   # 缺省本地 IPC：/run/appkeeper/<uid>/ak.sock
# auth_token = "<随机串>"           # 仅 tcp:// 形态必配，路径形态拒绝
log_buffer_size = "2MB"             # 每程序 out/err 共享内存日志缓冲的全局默认字节预算
                                    # （缺省 2MB；旧键 log_buffer_lines 已移除）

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
log = { max_size = "10MB", keep = 3, buffer_size = "1MB" }
                                    # buffer_size：该程序 out+err 共享的字节预算（缺省取
                                    # daemon.log_buffer_size / 内置 2MB；按程序覆盖生效）

[program.db]                        # 被 api 依赖的最小声明
command = "sleep 3600"
restart = "always"
```

控制面与 Web 控制台的项目投影携带只读字段 `log_buffer_bytes`：`daemon` 上为
全局默认字节数，每个程序上为该程序生效的字节上限（含 `log.buffer_size` 覆盖）。
旧投影字段 `log_buffer_lines` 已移除；控制台日志工具栏据此显示保留行数与该程序
生效的字节上限。

CLI 旗标对应：`compose --name/--desc`，`compose up` 仅 `--name`（desc 随声明
文件生效），`run` 的 `--name/--desc`（写进散装记录）。

高级配置：程序沙箱（Linux 上的 CPU / 内存 / 文件隔离）见
[doc/sandbox.md](doc/sandbox.md)；自定义动作见
[doc/actions.md](doc/actions.md)；Web 控制台凭据见
[doc/webui.md](doc/webui.md)。

## 控制面与远程管理

守护进程同一时刻只监听一种控制端点：缺省本地 IPC（unix socket / Windows
命名管道，身份由 OS 属主强制）；配置 `socket = "tcp://host:port"`（必配
`auth_token`）后即可远程操作：`ak -c <配置> ps`。
端点清单、鉴权与排障见 [doc/control-plane.md](doc/control-plane.md)。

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
`signal` 仅 unix；Windows 无符号链接权限时注册降级为硬链接（`sed -i` 式编辑
会断链，重跑 `ak compose .` 刷新）；`/etc/appkeeper` 需 root 写权限（非 root
用 `-c` 指向用户级配置）。

## 许可证

MIT，见 [LICENSE](LICENSE)。
