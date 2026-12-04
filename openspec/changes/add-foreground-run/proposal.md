## Why

在开发机上把一份 app 声明跑起来，现在只有两条路：起全局守护再 `ak compose up` 注册
给它，或者手写一份用户级 daemon 配置、另开终端常驻——前者是 root 的系统服务，控制
socket 普通用户够不着。为了在终端里跑一个 debug 二进制，这套太重：多一个常驻进程、
多一份配置、多一个状态目录，而声明本身已带齐重启、排序与健康检查所需的全部信息。

## What Changes

- 新增顶层动词 **`ak dev [dir] [-f FILE] [-e K=V]`**：以 `.appkeeper.toml`（或 `-f`
  指定文件）为唯一事实源，在**当前终端前台**、以**当前用户**运行整组程序，进程退出
  即结束。名字短、无别名；「前台、无守护、当前用户」由 help 首句说明。
- **独立入口，模式不由旗标选择**：不是 `compose` / `daemon` 下的子命令或旗标，漏打
  或打错一个词不会落到有副作用的命令上。`ak dev`（在本终端跑）与 `ak compose up`
  （注册给守护）分工明确。
- **零守护**：不联系、不拉起 daemon，不监听控制 socket，不读写 `app_dir` /
  `state_dir` / `log_dir`，不写用户停止记录；不需要 daemon 配置（显式 `-c` 仅取其
  `[app-default]` 默认值）。与在跑的 daemon 并存、互不干扰。
- **只用当前用户，拒绝 root**：euid 为 0（Unix）或以提权令牌运行（Windows）时以 2
  退出，不启动任何进程，不区分 sudo、root 登录还是容器。非 root 沿用既有身份规则：
  `user` 指向别的 uid 在启动前拒绝，`group` 为所属组放行，`umask` 生效。
- **声明里的程序全部启动**：`restart = "no"`（内置默认）只表示「退出后不重启」，
  不沿用守护「`no` 不拉起」的门槛。其余编排语义复用：`priority` / `depends_on`
  排序、`startsecs` / `startretries` 启动判定、四种重启策略与退避、`stop_timeout`
  优雅停止、`health_check` / `restart_on_unhealthy`；`unless-stopped` 在本模式等同
  `always`。
- **输出**：单程序原样继承 stdio（保留 TTY 语义）；多程序逐行加 `[<name>] ` 前缀
  （与 `ak log` 多程序渲染一致）；生命周期事件写 stderr。日志轮转字段与自定义
  action 在本模式忽略，各在 stderr 提示一次。
- **退出码按启动器惯例**：2 = 配置/用法错误；1 = fatal，或多程序时任一程序以非期望
  码结束；单程序声明透传程序的退出码；0 = 全部以期望码结束；130 = Ctrl+C / 信号
  停机。不引入守护不可达的 3。
- **边界**：不提供控制面、Web 控制台、自定义 action，也不能被 `ak ps/log/stop`
  寻址；`compose up` 的注册、撞名、`--force`、`--json` 语义完全不适用。`[app]`
  的 `name` / `desc` 不参与运行；`name` 不与目录名比对（那是注册表的规矩）。`ak dev`
  不接受内容微调与注册类旗标，声明文件是唯一内容事实源。

## Capabilities

### New Capabilities

- `foreground-run`: `ak dev` 的声明发现、无守护边界、当前用户与 root 拒绝、全量
  启动与编排/重启/健康、输出与运行身份、信号与退出码，以及与 `compose up` 的
  清晰分工。

### Modified Capabilities

（无）

## Impact

- **CLI**：`src/main.rs` 新增 `Dev` 子命令与参数解析；help 增一行示例，首句说明
  「在本终端前台运行、无守护、以当前用户」，并说明与 `ak compose up` 的区别。
- **配置**：`src/config.rs` 增加「仅装载 app 声明」的入口（不校验 daemon 必需的
  `log_dir` / `socket`），复用既有字段解析、`[app-default]` 合并、`-e` 占位符替换
  与相对路径渲染；root 拒绝在读取声明之前完成。
- **编排**：新增 `src/foreground.rs`，直接复用 `program.rs` 的 `ManagedProgram`
  （启动重试、重启策略、退避都在其中）与 `health.rs` 的探测，不复制任何策略；
  `ManagedProgram` 增加「启动形态」参数（输出接管方式、进程组归属、停止方式），
  守护路径的行为不变。
- **测试**：CLI 解析与校验单测；集成测试用短生命周期命令覆盖全量启动、排序、重启、
  信号优雅停机、退出码矩阵、root 拒绝、零落盘；`xtask e2e` 增加 `ak dev` 场景。
- **文档**：README / AGENTS 的动词表补 `ak dev` 一行；不改变既有命令行为。
- **兼容性**：纯新增动词，无配置字段变化、无迁移。
- **规范依赖**：建在 `unify-name-desc` 之上（`[app] name` / `desc` 两段，`id` 与
  `description` 被拒），须在该变更合入之后实施；`ak dev` 的旗标拒绝清单随之包含
  `--name` / `--desc`。
