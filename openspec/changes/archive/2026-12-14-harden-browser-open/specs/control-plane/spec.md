# Spec Delta

## ADDED Requirements

### Requirement: 浏览器启动命令的跨平台契约

`ak webui`、shell `open` 与 `ak dev` 的非提权调用 SHALL 共用同一浏览器启动命令，
并在 Linux 及其它 Unix、macOS、Windows 上各自把完整 URL 交给系统默认浏览器：Unix 用
`xdg-open <url>`，macOS 用 `open <url>`，Windows 用 `cmd /C start "" "<url>"`。
Windows 上 MUST NOT 让 URL 成为 `start` 的首个带引号参数（`start` 会把它当作窗口
标题，结果是开出一个控制台窗口而不是浏览器）。每条路径 MUST 只启动一个 launcher，
MUST NOT 在失败后回退尝试其他 launcher。

#### Scenario: Unix 与 macOS 直接传 URL

- **WHEN** 在 Linux 或 macOS 上启动浏览器打开控制台 URL
- **THEN** 启动命令为 `xdg-open <url>` 或 `open <url>`，完整 URL 作为唯一参数原样传入

#### Scenario: Windows 以空标题调用 start

- **WHEN** 在 Windows 上启动浏览器打开控制台 URL
- **THEN** 启动命令为 `cmd /C start "" "<url>"`：空标题在前，完整 URL 作为第二个带引号
  参数交给默认浏览器，MUST NOT 退化为开出一个标题为 URL 的控制台窗口
