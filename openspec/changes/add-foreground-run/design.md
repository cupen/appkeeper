## Context

- `ak` 当前只有两条运行路径：`daemon start`（全局单例守护，控制面 socket +
  `app_dir` 注册 + 日志目录）与 `compose up`（声明式注册，daemon-first）。
  两者都要求先有一个常驻 daemon。在开发机上这个前提很重：系统 daemon 以 root
  运行、控制 socket 普通用户够不着，用户级的默认落点也归 root 所有，于是要么
  sudo，要么手写一份用户级 daemon 配置并另开终端常驻。动机见 proposal.md。
- app 声明（`.appkeeper.toml` / 任意 `-f` 文件）已经承载全部运行信息：
  `command`/`args`、`work_dir`、`env`、`user`/`group`/`umask`、`restart`/
  `exit_codes`/退避、`priority`/`depends_on`、`startsecs`/`startretries`、
  `stop_timeout`、`health_check` 系列、`[app]` 默认值。
- 编排的落点在 `program.rs`：`ManagedProgram` 自带 7 态状态机、启动重试
  （`start_failures` / `startretries`）、重启调度与退避（`schedule_after_exit`
  / `backoff_delay`），重启判定是 `RestartPolicy::restarts_on_exit` 纯函数；
  `supervisor.rs` 在其上叠加命令队列、注册表与巡检。`health.rs` 只依赖探测配置
  与一个记录结果的入口。
- `ManagedProgram::spawn` 目前写死了守护形态：stdin 接 /dev/null、stdout/stderr
  接管道交给 `pump` 落盘，Unix 下 `process_group(0)` 独立进程组；`stop` 以
  `killpg` 停整组。
- 身份可行性的既有门槛是 `check_identity_feasible`：euid 为 0 时任意身份可切，
  非 root 只能同 uid、所属组。
- 内置默认 `restart = "no"`（`DEFAULT_RESTART`）；守护启动时 `no` 不拉起，
  补救路是 `ak start`。
- 本变更建在 `app-id-name-desc` 之上：`[app]` 有 `id` / `name` / `desc` 三段，
  `id` 与记录文件名的一致性在解析入口（`resolve_app`）里比对。
- `compose up` 已有完整的声明发现、`-e` 占位符替换、相对路径渲染与命令解析
  规则；`ak dev` 复用同一套渲染，只是不落盘、不注册。

## Goals / Non-Goals

**Goals:**

- 一条命令按声明把整组程序跑在当前终端里：`ak dev`（缺省 `.`）或
  `ak dev -f path/to/app.toml`。
- 只以当前用户运行：root 一律拒绝；不要求 daemon 配置；不产生任何注册/状态/
  日志文件；Ctrl+C 退出后不留孤儿进程。
- 编排语义与守护一致，重启/退避策略只有一份实现。
- 与常驻 daemon 完全解耦：同一份声明可同时在两边跑（端口冲突由用户负责）。

**Non-Goals:**

- 不做注册（`app_dir`）、撞名检测、`--force` 覆盖、`--id` / `--name` /
  `--desc` 重命名。
- 不提供控制面 API、Web 控制台、`ps/log/pid/stop` 外部寻址。
- 不执行自定义 action：声明里写了就忽略并提示一次。
- 不落盘日志、不做轮转/环形缓冲；不做持久化的用户停止记录（`unless-stopped`
  在同一次运行内按 `always`）。
- 不做文件监听、热重载或自动重建——`dev` 只负责「把声明跑在终端里」。
- 不支持容器 PID 1 场景，不做孤儿回收。
- 不改变 `daemon` / `compose` / `run` 的任何既有行为。

## Decisions

### D1 动词选 `ak dev`，独立顶层、无别名

- 语义：`ak dev` = 把声明跑在本终端（当前用户，无守护）；`ak compose up` =
  注册并交给守护（持久、可被 CLI/控制台寻址）。
- 入口名要满足两条：打不错——没有旗标决定模式，也没有只差一个词的邻居；
  一眼看懂——短、好记。`dev` 两条都满足。
- 名字本身不说明「无守护」，由 help 首句说清：`Run an app declaration in this
  terminal as the current user (no daemon, nothing registered); Ctrl+C stops it`。
- 备选被否决：
  - 挂在 `ak compose` / `ak daemon` 下加旗标（如 `compose up --foreground`）：
    漏打旗标就落到「写注册表」或「拉起全局 daemon」上，两种后果都是静默的。
  - `ak up`：与 `ak compose up` 只差一个词而后果相反（前者零落盘，后者写注册
    表并交给守护）；`up` 在 ak 的词汇里已经是「注册给守护」。
  - `ak foreground`：「前台运行」不是用户词，看不出在做什么。
  - 给 `ak daemon start --foreground` 套 shell 别名：仍然需要 daemon 配置、
    socket 与 `app_dir`，正是要解决的问题本身。
  - clap 别名（如 `fg`）：一个动词两个名字，`help` 里反而看不出该用哪个。
- 日常嫌长可以在项目侧包一层（shell alias 或任务脚本），ak 不替用户做这件事。

### D2 不依赖 daemon 配置

- 缺省不读取任何 daemon 配置：程序字段按 `[program.*]` > `[app]` > 内置默认
  解析；`[app-default]` 仅当用户显式传 `-c/--config` 时参与合并。
- 前台模式不校验 daemon 运行必需键（`log_dir` 绝对路径、`socket` 形态、
  `tcp://` 与 `auth_token` 组合、`webui.listen`）——这些键与本次运行无关，
  强校验只会让「只想跑一个声明」的用户被迫准备一份守护配置。
- 显式 `-c` 指向的文件仍做 app 声明相关校验；daemon 专属键忽略。
- 备选被否决：总是加载平台默认 daemon 配置。用户级运行会意外读到
  `/etc/appkeeper/daemon.toml`（可能不可读），且把 root 的 `[app-default]`
  带进用户进程，行为不可预测。

### D3 声明里的程序全部启动，`restart = "no"` 只管退出后

- 守护的「`no` 不拉起」门槛回答的是「守护启动时该恢复哪些」，补救路是
  `ak start`。dev 模式没有控制面，被跳过的程序永远起不来；而 `no` 是内置
  默认，一份没写 `restart` 的普通声明会打几行跳过提示后以 0 退出，什么都没跑。
- 用户敲 `ak dev` 就是要跑这份声明，所以全部启动；`no` 只决定退出后不重启
  （`ManagedProgram` 的现有行为，无需改动）。
- 备选被否决：沿用守护门槛。理由同上。

### D4 只以当前用户运行，euid 为 0 一律拒绝

- 判定只看 euid（Unix）或提权令牌（Windows），不看 root 是怎么来的：sudo、
  root 登录、容器一视同仁。检查在读取声明之前完成，退出 2。
- 理由：本模式的目的就是「以我的身份、在我的终端里跑」。root 下身份规则会
  分叉（可切任意 uid、没写 `user` 就以 root 跑），顺手一个 `sudo ak dev` 就会
  在项目目录留下 root 文件。拒绝之后 dev 模式的身份矩阵只有一行——非 root、
  同 uid——直接复用 `check_identity_feasible`。
- 备选被否决：
  - 放行 root 并沿用守护规则：语义变成「不要求 sudo」而非「不支持 sudo」。
  - 只拦 sudo（看 `SUDO_USER`）：`doas`、`su` 拦不住，且把判定绑在一个环境
    变量上。
- 代价：容器 CI（常以 uid 0 运行）用不了 `ak dev`。动词叫 `dev`、目标是开发机，
  接受；真有 CI 场景再单独放开。

### D5 复用 `ManagedProgram`，用「启动形态」参数化，不复制策略

- 状态机、启动重试、重启调度与退避都已在 `ManagedProgram` 里，重启判定是
  `RestartPolicy::restarts_on_exit`。`foreground.rs` 只写它缺的外壳：主循环
  （定时 `tick`）、`priority` / `depends_on` 排序与就绪等待、健康探测的调度、
  信号处理、输出转发、退出码汇总。
- `ManagedProgram::spawn` 需要一个启动形态参数，三种取值：
  - 守护（现状，缺省）：独立进程组，输出交给 `pump` 落盘；`stop` 用 `killpg`
    停整组。守护路径的行为不变。
  - dev 直通（单程序）：继承 `ak dev` 的 stdio，不建独立进程组（子进程留在
    终端前台进程组，才有 TTY）；`stop` 向子进程 pid 发信号而不是 `killpg`——
    沿用 `killpg` 会找不到进程组，优雅停止直接退化成 SIGKILL。
  - dev 前缀（多程序）：独立进程组，stdout/stderr 接管道，由 `foreground.rs`
    逐行加前缀写到 `ak dev` 的 stdout；不接 `pump`，不写文件。
- `ManagedProgram` 另需暴露最后一次退出的数值码与「是否被信号终止」，供退出码
  汇总使用。
- 备选被否决：
  - 把策略复制一份进 `foreground.rs`：两份重启/退避实现，是后续工作要多还的债。
  - 先抽一层「退出源」抽象再写 dev：那是容器执行后端的前置，不在本变更范围；
    `ManagedProgram` 已可直接复用，不必预支。

### D6 输出：单程序直通，多程序加前缀

- 声明只有 1 个程序：子进程 `stdout`/`stderr` 直接继承 `ak dev` 的 stdio，
  不转发、不加前缀——保留 TTY 检测、颜色与行缓冲语义（开发实例多为单程序）。
- 声明有多个程序：两路输出按行转发，每行前缀 `[<program>] `，与 `ak log`
  多程序的渲染一致；行在换行处切分，退出时 flush 残留。
- `ak` 自身的生命周期事件（starting / running / exited / restarting / unhealthy /
  stopping）统一写 stderr，不污染程序的 stdout。
- 声明里的 `log` 表（`max_size` / `keep`）与自定义 action 在本模式没有意义：
  忽略，并各在 stderr 打印一次说明。同一份声明因此可以同时用于 `ak dev` 与
  `ak compose up`。
- 备选被否决：全部走管道加前缀。单程序时会破坏 TTY 检测，而单程序正是主要形态。

### D7 信号与退出码

| 结束方式 | 退出码 |
|---|---|
| 配置、声明解析、用法错误，或 root 拒绝 | 2 |
| 程序 `fatal` 导致中止 | 1 |
| 多程序：任一程序以非期望码结束 | 1 |
| 单程序：程序结束且不再重启 | 透传程序的退出码；被信号终止则 128 + 信号号 |
| 全部以期望码结束 | 0 |
| Ctrl+C / SIGTERM / SIGQUIT / SIGHUP 停机完成 | 130 |

- Unix 捕获 SIGINT / SIGTERM / SIGQUIT / SIGHUP，Windows 捕获 Ctrl+C /
  Ctrl+Break。收到后：停止所有重启调度（含退避中的等待）→ 按启动逆序停止全部
  程序（优雅终止，等待 `stop_timeout` 后强杀）→ 全部回收后退出 130。
- 信号处理幂等：停机过程中重复收到信号不重复执行、不缩短既定 `stop_timeout`，
  也不升级为立即强杀。
- 单程序直通时，子进程与 `ak dev` 同在终端前台进程组，Ctrl+C 由终端同时送达
  两者；`ak dev` 的处理器仍按守护语义向子进程请求优雅终止，子进程先后收到
  SIGINT 与 SIGTERM。
- 退出码取启动器惯例（`cargo run`、`docker compose`）：
  - 透传：`restart = "no"` 是内置默认，程序崩了却返回 0 会骗过 `ak dev && next`。
  - 130：前台命令以 0 退出时 bash 会继续执行 `&&` 之后的命令，130 让链条断掉。
  - 单程序透传与 ak 自己的 2（配置错误）撞码时靠 stderr 区分；`fatal` 恒为 1。
- 前台模式不产生「守护进程不可达」，退出码 3 不使用。

### D8 声明发现、渲染与 `id` 处理复用 `compose up`

- `dir` 缺省 `.`；只在该目录找 `.appkeeper.toml`，不向上递归；`-f/--file`
  显式指定任意文件名。找不到时列出查找过的路径，退出 2。
- `-e/--env NAME=VALUE` 可重复，替换规则与 `compose up` 相同：
  `${NAME}` / `${NAME:-default}` / `$$`；未知占位符（含运行期动作变量）原样
  保留。替换只作用于内存中的运行定义，不落盘。
- 相对路径（`work_dir` 等）以声明文件所在目录为基准解析；`command` 单行按
  shell 词法拆分（不经 shell），首 token 为裸命令名时按提交方环境解析为绝对
  路径。与 `compose up` 的渲染结果一致，只是不写注册记录。
- `[app] id`：`ak dev` 把声明的 `id`（有则用）否则目录名作为渲染入口的标识
  参数。`app-id-name-desc` 把 `id` 与记录文件名的一致性比对放在解析入口里，
  这样比对自然成立，不必给共享渲染路径加「跳过」开关；`ak dev` 自己也不拿
  `id` 比对目录名——那是注册记录的规矩。`name` / `desc` 不参与运行。
- `depends_on` 只允许引用本次声明内的程序；引用未知程序按校验错误拒绝。

### D9 边界：零落盘、与 daemon 并存

- `ak dev` 不创建/修改 `app_dir`、`state_dir`、`log_dir` 下任何文件；退出后
  除子进程自身的业务产物外不留痕迹。
- 不检测同名注册记录：即使 `app_dir` 已有同名 compose app 在跑，`ak dev` 仍按
  声明启动自己的一份；端口等资源冲突由程序自身报错，`ak dev` 不预判。
- 一个声明可以在多个终端各跑一份——不设锁、不抢单例。

### D10 与既有命令的分工

| 需求 | 命令 |
|---|---|
| 按声明在本终端跑（当前用户），退出即结束 | `ak dev` |
| 注册给守护、长期运行、可 `ps/log/stop` | `ak compose up` |
| 注册一个临时命令行（散装程序） | `ak run --` |
| 守护进程自身 | `ak daemon start` |

`ak dev` 拒绝 `--id` / `--name` / `--desc` / `--force` / `--json` / `--restart` 等
内容与注册类旗标（clap 未知参数，退出 2）；声明文件是唯一内容事实源。

## Risks / Trade-offs

- **名字不说明「无守护」** → help 首句直说，README 用一句话对照 `ak dev` 与
  `ak compose up`。
- **`restart = "no"` 的含义与守护启动门槛不同** → help 与 README 明说
  「`no` = 退出后不重启，程序照样启动」。
- **单程序直通改变停止方式**：`ak dev` 只能向子进程 pid 发信号，孙进程收不到
  `ak dev` 的 SIGTERM（终端 Ctrl+C 时由终端直接送达）；单独 `kill <ak dev pid>`
  时，脱离了子进程的孙进程可能残留 → 接受：与在终端里直接运行该程序的行为一致。
- **透传退出码与 ak 自己的 2 撞码** → stderr 说明来源；`fatal` 恒为 1。
- **多程序输出加前缀改变 TTY 语义**：子进程看不到 TTY，颜色/进度条可能退化
  → 接受：多程序以聚合输出为主。
- **与 `app-id-name-desc` 的先后**：本变更须在其之后实施；顺序颠倒则 D8 的 `id`
  处理失去前提 → tasks 以其为前置条件。
- **Windows 进程树兜底**：沿用 Job Object（kill-on-close）；被 SIGKILL 强杀时
  Unix 侧无法兜底，与 daemon 的限制相同。

## Open Questions

- 是否需要 `--quiet`（只输出生命周期事件、丢弃程序输出）？v1 不做，等真实需求。
- 是否需要把生命周期事件做成 `--json` 行流供脚本消费？v1 不做。
