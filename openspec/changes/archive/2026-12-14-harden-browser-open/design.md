# Design

## Context

- `src/webui_open.rs` 的 `browser_command`（三段 `#[cfg]`）是 `ak webui`（`launch_browser` → `launch_routed` 的 Direct 分支）、shell `open` 与 `ak dev`（`open_url` → `launch_browser_with(url, Silent)`）共用的启动命令；`launch_as_caller` 是 unix 提权交还路径，独立解析 `xdg-open` / `open`，本变更不碰。
- `src/foreground.rs` 的 `try_open` 在 `!gui_available()` 时直接 return，是唯一完全无声的分支；其余失败经 `open_url` 返回 Err，在 `dev-browser` 线程里打印一行 `ak: warning: could not open the console URL: …`。
- `NO_GUI_HINT`（`ak webui` 用）文案指向 stdout；dev 的 URL 打在 stderr（`ak: dev webui: <url>`），不能复用同一句。
- Windows 现写法 `cmd.args(["/C", "start"])` + `raw_arg("\"{url}\"")`，命令行为 `cmd /C start "<url>"`；`start` 把首个带引号参数当窗口标题。归档 `handoff-webui-browser` 任务 4.3 记为「待 Windows 验证」。
- 本机没有 Windows / macOS 工具链，Windows 分支无法在此编译或实跑。
- e2e 的 dev 控制台段（`dev_console_scenarios`）用 PATH 注入伪 `xdg-open` 并设 `DISPLAY=:0` 强制图形分支；`spawn_dev` 只能 `env()` 覆盖、不能移除变量。

## Goals / Non-Goals

**Goals:**

- 无图形会话时，dev 终端在 URL 行之后给出恰好一行原因。
- Windows 启动命令不再把 URL 当作窗口标题。
- 三平台的启动参数构造在本机可单测。
- 零新依赖、零旗标变化、零退出码变化。

**Non-Goals:**

- 不引入 `webbrowser`（评估见 D4）。
- 不加回退 launcher 链、不读 `$BROWSER`、不做 WSL 互操作。
- 不加「强制尝试打开」的旗标或环境变量覆盖。
- 不改 `ak webui` / shell `open` 既有降级文案与退出码，不改提权交还路径。

## Decisions

### D1：提示在 `try_open` 同步打印，文案是 `webui_open` 里的纯函数

dev 的 URL 行由 `DevConsole::start` 同步 `eprintln!`；提示紧随其后在同一线程打印，顺序固定为「URL → 提示」，不依赖线程调度。文案与 `NO_GUI_HINT` 并列放在 `webui_open.rs`（纯函数或常量，单测断言内容），前缀沿用 `ak: warning:`——运行并未失败，MUST NOT 用 `error:`，且与 dev 另一条降级一致。内容要点：未检测到图形会话（`DISPLAY` / `WAYLAND_DISPLAY` 未设置）→ 未打开浏览器 → 手动打开上面那行 dev webui URL（dev 的 URL 在 stderr，不说 stdout）。

`--no-open` 时 `open == false`、`try_open` 不被调用，保持静默；`--no-webui` 既无 URL 也无提示。

备选：复用 `NO_GUI_HINT`（文案说 stdout，对 dev 是错的）；在 `dev-browser` 线程里打印（与 URL 行竞态）；用 `ak: note:` 前缀（与既有降级不一致）——均否。

### D2：Windows 尾部参数提为纯函数，`browser_command` 只在 windows 目标上拼装

`fn windows_start_tail(url: &str) -> [String; 2]` 返回 `["\"\"", "\"<url>\""]`，标 `#[cfg(any(windows, test))]`；`browser_command` 的 windows 分支在 `cmd.args(["/C", "start"])` 之后逐个 `raw_arg`。

理由：`Command::get_args()` 不回显 `raw_arg`，只有纯函数才能在本机单测断言 Windows 的参数构造；`raw_arg` 必须保留——普通 `args` 会把 `""` 再转义成 `"\"\""`。

不选 `ShellExecuteW`：要给 `windows-sys` 加 `Win32_UI_Shell` 等特性并写 `unsafe` FFI，本机无法编译验证；`start ""` 只改参数串，Windows 编译风险与现状相同。不选 `rundll32 url.dll,FileProtocolHandler`：可行，但与归档任务 4.3 已写明的修法不一致。

### D3：三平台参数构造单测的边界

- unix：保留既有 `browser_command_uses_xdg_open_with_the_url`。
- macOS：新增 `#[cfg(target_os = "macos")]` 的 `browser_command` 断言（`open` + 唯一 URL 参数），只在 macOS 上编译运行。
- Windows：`windows_start_tail` 单测在所有平台运行，断言空标题在前、URL 带引号在后。

不做「把 `browser_command` 改成接收平台参数的纯函数」的重构：本变更的 Windows 增量全部落在尾部两个参数上，纯函数已覆盖；重构会给三段 `#[cfg]` 引入一层映射并扩大 diff。

### D4：不引入 `webbrowser`（已评估）

收益：Windows 走注册表默认浏览器命令行（`AssocQueryStringW` + `%1`），macOS 走 `NSWorkspace`，Linux 先 `$BROWSER` 再 `xdg-open` 与桌面启动器链，WSL 可调宿主机浏览器。

不解决本问题：无图形会话时它同样依次失败；「无声跳过」是 dev 自己的判定，与启动器无关。

代价：`url` → `idna` → `idna_adapter` → ICU4X（`icu_normalizer` / `icu_properties`）与 macOS 的 `objc2` 三件套，当前 `Cargo.lock` 均无；覆盖不了 `launch_as_caller` 的提权交还（要么留两套启动器）；Linux 上图形浏览器是后台 spawn、不看退出码，丢掉「launcher 非零退出 → 告警原因」；e2e 的伪 `xdg-open` 会被 `$BROWSER` 抢先。

结论：本变更不引。将来若要 WSL / `$BROWSER` / 原生 macOS，另开变更并单独权衡两套启动器。

## Risks / Trade-offs

- [Windows 真实行为仍未实机验证] → 参数构造由跨平台单测锁定；tasks 保留「待 Windows 实测」项，回填归档任务 4.3。
- [无图形会话多出一行 stderr] → CI / 容器里的 `ak dev` 每次多一行；只有一行、`ak: warning:` 前缀、不影响退出码；需要完全旧行为的用 `--no-webui`。
- [提示行与 URL 行的顺序] → 同线程同步打印，无竞态；e2e 断言顺序。
- [URL 含 cmd 元字符] → 控制台 URL 形如 `http://host:port/?token=<hex>`，无 `&` / `%`；带引号传给 `start` 时 `&` 亦安全。

## Migration Plan

无数据迁移、无旗标 / 协议变化。回滚 = 还原 `try_open` 的静默 return 与 `browser_command` 的 windows 分支。

## Open Questions

无。
