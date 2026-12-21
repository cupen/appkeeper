# appkeeper — Agent Instructions

轻量级进程守护工具（Rust）：按 TOML 声明守护任意多个子进程——退出后指数退避重启、stdout/stderr
落盘、Ctrl+C / SIGTERM 优雅停机、Windows Job Object 清理进程树。

## 核心约定

- **控制面端点单键双形态**：由 `[daemon] socket` 决定，同一时刻只监听一种。缺省是**本地 IPC**
  （unix `/run/appkeeper/<uid>/ak.sock`、Windows 命名管道，身份由 OS 属主强制）；显式 `tcp://host:port`
  时走 Bearer 准入，`auth_token` 必配（路径形态下拒绝该键）。
- **传输形态细节只允许出现在一个模块里**：IPC 的权限与陈旧端点清理、TCP 的解析与拨号、命名管道 DACL
  都封在那一处；上层不出现端点原始串，形态判断只走一个判定函数。该模块内不出现 HTTP 语义。
- **控制面准入**：IPC 即 socket 属主，忽略 Authorization 头；TCP 除健康检查端点外一律要凭据。
- **内嵌 Web 控制台**由 `[webui]` 段驱动，缺省关闭，`ak config --reload` 热生效。`auth_token` 缺省为
  保留值 `auto`（守护启动时随机生成、仅存内存，`ak webui` 打开带引导 token 的 URL 自动换 cookie
  会话），也可配固定 token；控制台接口与 WebSocket 一律要求会话，没有免鉴权模式。token 的唯一出口是
  受控制面准入保护的 `GET /v1/webui`。
- **CLI 动词面**：
  - `daemon` 子命令族是唯一守护入口（`start` 缺省后台 / `start --foreground` / `install` /
    `uninstall` / `shutdown` 停全部程序并退出）；裸 `ak daemon` 是退出码 2 的用法错误。
  - `dev` 是本终端前台开发运行：读与 `compose up` 同一份声明（`dir/appkeeper.toml`、`-f` 任意文件、
    不向上查找、`${NAME}`/`${NAME:-默认}`/`$$` 替换），以当前用户直接起子进程——不联系守护进程、
    不写 `app_dir`/`state_dir`/`log_dir`；euid 0 / 提权会话在读声明前即退出码 2。单程序按
    `ak dev` 自身的 stdin+stdout 是否都是终端选形态：都是终端时走 pty（独立 session/进程组、
    子进程看到 TTY、转发 stdin 字节与窗口尺寸/SIGWINCH、退出与错误路径恢复 termios），否则
    stdin 继承、stdout/stderr 管道（`isatty=false`）+ 独立进程组 + 原始回显；`--no-webui` 只
    关闭控制台，不改变该形态；多程序按 `priority`/`depends_on` 拓扑启动、管道 + 前缀
    `[<名>] ` + 独立进程组。程序输出始终进 pump/ring；dev 默认 `log.file=false` 不写日志文件，
    声明 `log.file=true` 时写 `{声明目录}/.appkeeper/logs/{name}.{out,err}.log` 并按
    `max_size`/`keep` 轮转，不触碰守护 `log_dir`。停止对整组 SIGTERM→等直接子回收且组空
    ≤ `stop_timeout`→整组 SIGKILL→等空（自然退出先清理残留）；信号（INT/TERM/QUIT/HUP）入口
    先向活着的程序组转发 INT/QUIT，再按启动逆序整树停止并以 130 退出（单程序非信号退出透传
    退出码）。
  - `start|stop|restart <app> [<program>]`：裸 `<app>` 整 app 按序扇出，第二参数收窄单程序；`start`
    返回 `{程序名, 配置路径, PID}` 并支持 `--json`。`--app` 旗标已删。
  - `run` 仅用于 ad-hoc 注册（`--`/`--cmd` 二选一，`--name` 命名），**daemon-first**：经控制面由守护
    进程执行；先启动成功、后落盘；守护离线一律退出码 3 且不隐式拉起；裸 `run` 是退出码 2 的用法
    错误。**同名默认拒绝**——应用名已注册（记录在盘 / 内存 app / 同名程序）且未带 `--force` 时一律
    409、零副作用；`--force` 才覆盖，逐字节比较新旧配置，**无差异为空操作**（退出 0，不写盘/不重启/
    不拉起），有差异则原子重写后停旧启新；`--force` 不放行跨 app 名冲突与外部部署配置写保护。
  - `webui`：打开内嵌控制台（auto 模式 URL 带引导 token）；`--print-url` / `--json` 不打开浏览器；
    守护离线退出 3、控制台未启用或未伺服退出 1；经 sudo 调用时浏览器在调用者的桌面打开。
  - `config`：daemon 配置动作 init/set/get/delete/edit/reload；`--reload` 在线重扫，可与 `--set`/
    `--delete`/`--edit` 组合、与 `--get`/`--init` 互斥；`[daemon]` 的死键 host/port 报错。
  - `ps/start/stop/restart/log/pid/apply` 走控制端点；`ps` 缺省只读在线投影，`--all` 合并本地注册表
    （离线降级为注册表清单并退出 0），`--out json|table`。
  - `compose` 按路径形态分派（目录或 `.toml` → 既有注册；其他普通文件 → 生成脚手架声明；`apply all`
    的 `all` 是全量保留字；`--apply` 保留离线隐式拉起）。`remove` 是纯在线调用，**不做本地直删**，
    守护离线退出 3，成功即由守护清理注册与内存状态、无需 apply。
  - 顶层 `reload` 已删。
- **移除与 apply 守卫**：移除只接受 `stopped/exited/fatal` 态的程序，`running/starting/stopping/backoff`
  一律拒绝（409）；apply 在改动任何状态前用同一判定整批预检，`--restart` 不豁免、范围外不阻塞。
- **ad-hoc 暂存**：已启动未落盘的 app 处于暂存态，巡检的检测合并不得把它当垃圾清掉。
- **前端嵌入**：release 构建时自动构建前端并嵌入二进制，debug 默认跳过前端工具链（无 Node 时回退
  占位页）；`dist/` 不提交。

## Build & Run

```bash
cargo build --release                  # 产物 target/release/ak(.exe)

cd webui && pnpm install
pnpm exec tsc --noEmit && pnpm test && pnpm build   # 类型检查 + 测试 + 产出 dist/，之后 cargo build 重新嵌入
pnpm dev                               # HMR（:5273），代理 /api /health /ws → 127.0.0.1:9877

cargo run -p xtask -- e2e             # 验收 e2e：CLI 检出/apply/范围/--restart/compose、remove 守卫、
                                       #   playwright 浏览器段（--no-browser 跳过）、bench firehose 冒烟
cargo run -- validate                  # 校验 daemon 配置 + 全部注册应用
cargo run -- daemon start --foreground # 守护（缺省后台 `daemon start`；config --set webui.listen=... +
                                       #   config --reload 可热开启控制台）
cargo run -- ps                        # 控制面 CLI（--all 含未运行 app，--out json 等价 /v1/status）

cargo run -p appkeeper-bench -- --case firehose --duration 10
                                       # 基准四 case：firehose/rotation/fanout/drip；缺省自带隔离环境，
                                       #   --socket <path> 连同机 daemon，--json <path> 导出报告
scripts/docker-test.sh                 # Docker 一次性全量验收（单测 + webui 三连 + e2e + bench 报告），
                                       #   产物落 docker-out/<时间戳>/；--region cn / --no-build / --stages
```

CI 门禁：`cargo fmt --all --check`、`cargo test`（ubuntu + windows）、webui 的 `pnpm exec tsc --noEmit` +
`pnpm test`；发布在构建矩阵前另跑前端三连。

## OpenSpec 规范驱动开发（`.agents`）

本仓库用 [OpenSpec](https://github.com/Fission-AI/OpenSpec) 管理变更流程：技能在
`.agents/skills/openspec-*`（propose / apply-change / archive-change / sync-specs / update-change /
explore），规范与变更在 `openspec/`（`specs/` 存能力规范，`changes/` 存进行中的变更与 `archive/`），
config 为 `openspec/config.yaml`（schema: spec-driven）。需要 `openspec` CLI（技能按 ≥ 1.12 生成；下列
命令在 2.3.0 上核对过）。

- **先规划后编码**：非平凡变更先走 `openspec-propose` 产出提案工件；提案只做规划，不得在同一次响应里
  顺手改业务代码。实施须等用户明确批准后调用 `openspec-apply-change`。
- 新建 `openspec new change "<name>"`；状态 `openspec status --change "<name>" --json`；校验
  `openspec validate "<name>" --type change`（2.3.0 没有 `--change`，`--changes` 是校验全部变更）；
  归档 `openspec archive "<name>" --yes`，归档前用 `openspec validate --specs` 确认主规范无损合入。
- 遵循各技能 `SKILL.md` 声明的边界（如 propose 的 planning boundary）。

## Constraints

- 前端改动后必须 `pnpm exec tsc --noEmit && pnpm test && pnpm build`，再 `cargo build`，否则二进制里嵌的
  是旧前端。
- 后端进程管理逻辑（重启退避、Job Object、信号处理）涉及平台差异（unix `libc` / windows-sys），改动需
  两条平台路径都过一遍。
- Web 控制台与控制面共享同一份状态投影与命令队列：改状态字段/命令语义时，`/v1`、`/api`、WS 帧三处
  必须同源修改。
- 视觉取值统一走设计令牌（字号六档 11/12/13/14/16/20px、程序行与侧栏节点行高 28px、控件高 32px）；图标
  一律内联 SVG，禁 Unicode 字符充当图标；下拉/复选框/分段控件自绘；对比度有测试锁住下限。
- `ureq` 只用于探测（用户程序健康检查、控制台可达性），不得用它接回控制面。
