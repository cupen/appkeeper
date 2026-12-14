# Tasks

## 1. 无图形会话的原因提示（dev）

- [x] 1.1 `src/webui_open.rs` 新增 dev 用的无图形会话提示（纯函数或常量）：`ak: warning:` 前缀、单行、说明 `DISPLAY` / `WAYLAND_DISPLAY` 未设置故未打开浏览器、并指向上面那行 dev webui URL（不说 stdout）；单测断言前缀、单行与要点；验证：`cargo test -p appkeeper webui_open` 通过
- [x] 1.2 `src/foreground.rs` 的 `try_open` 在 `!gui_available()` 时同步打印该提示（恰好一行，紧跟 URL 行），不 spawn 线程、不启动 launcher；`--no-open` 与 `--no-webui` 路径保持静默；验证：`cargo test -p appkeeper foreground` 通过且 `cargo build` 无新增告警
- [x] 1.3 e2e：`dev_console_scenarios` 新增一步（DC13）——以移除 `DISPLAY` 与 `WAYLAND_DISPLAY` 的环境启动 `ak dev`（`spawn_dev` 需支持移除变量，或就地构造 `Command`），断言 URL 行仍在、其后恰有一行无图形会话提示、伪 `xdg-open` 标记文件为空、SIGTERM 后退出码 130；验证：`cargo run -p xtask -- e2e --no-browser` 通过并输出该步
- [x] 1.4 README 的 `ak dev` 控制台段落补一句：无图形会话时不打开浏览器，并给出一行原因；验证：文档描述与 1.3 的 e2e 断言一致

## 2. Windows 启动命令与三平台参数构造

- [x] 2.1 `src/webui_open.rs` 新增 `windows_start_tail(url) -> [String; 2]`（`#[cfg(any(windows, test))]`）返回 `["\"\"", "\"<url>\""]`，`browser_command` 的 windows 分支改为 `args(["/C", "start"])` 之后逐个 `raw_arg`；单测在所有平台断言空标题在前、URL 带引号在后；验证：`cargo test -p appkeeper webui_open` 通过
- [x] 2.2 补 macOS 的 `browser_command` 断言（`#[cfg(target_os = "macos")]`：`open` + 唯一 URL 参数），保留既有 unix 断言；本机无 macOS 目标时以代码走查为准并在任务里注明；验证：unix 上 `cargo test -p appkeeper webui_open` 通过
- [x] 2.3 回归：`cargo test --workspace` 与 `cargo run -p xtask -- e2e --no-browser` 全绿，且 `Cargo.toml` / `Cargo.lock` 无新增依赖（`git diff --stat Cargo.toml Cargo.lock` 为空）；验证：两条命令均退出 0

## Workflow follow-up

- 在 Windows 实机上跑一次 `ak dev` 与 `ak webui`，确认默认浏览器打开 URL 而不是标题为 URL 的控制台窗口；结论写进归档说明（参数构造已由 2.1 的单测锁定，实机打开此前未验证）。
- 归档前执行 `openspec validate --specs`，然后 `openspec archive harden-browser-open --yes`。
