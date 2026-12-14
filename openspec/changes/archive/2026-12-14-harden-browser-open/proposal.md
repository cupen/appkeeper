# Proposal: harden-browser-open

## Why

`ak dev` 在检测不到图形会话（`DISPLAY` 与 `WAYLAND_DISPLAY` 均未设置）时直接跳过浏览器打开，终端既没有告警也没有原因，用户看到的就是「什么都没发生」——本次排查中这是唯一完全无声的失败分支。同一启动器在 Windows 上以 `cmd /C start "<url>"` 传参，`start` 会把首个带引号的参数当作窗口标题，结果是开出一个标题为 URL 的控制台窗口而不是浏览器；仓库归档的 `handoff-webui-browser` 已记下这个疑点，但任务 4.3 至今未勾。`ak dev` 需要在 Linux、macOS、Windows 上都能把控制台 URL 交给系统默认浏览器，并在打不开时让人看得见原因。

## What Changes

- `ak dev` 在无图形会话时输出一行 `ak: warning:` 说明未打开浏览器的原因并指向已打印的 URL；仍然不启动任何 launcher，URL 输出、程序运行与退出码不变。`--no-open` / `--no-webui` 保持静默。
- Windows 启动命令改为 `cmd /C start "" "<url>"`（先给空标题），使 URL 被当作地址交给默认浏览器；仍然只用一个 launcher、不回退。
- 把三平台的启动参数构造提成可在本机单测断言的纯函数，补齐 Windows / macOS 的命令构造单测（现有单测只覆盖 unix 的 `xdg-open`）。
- e2e 增加无图形会话的 dev 场景：断言提示行、URL 仍在、伪 launcher 未被调用、退出码不变。
- 不引入任何新依赖。已评估 `webbrowser` crate：它不解决「无声跳过」这一根因，且要带入 `url` / `idna` / ICU4X 以及 macOS 的 objc2 依赖，详见 design。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `foreground-run`: 「dev 控制台旗标与浏览器打开」——无图形会话时由静默跳过改为跳过并给出一行原因提示。
- `control-plane`: 新增「浏览器启动命令的跨平台契约」——三平台各自如何把完整 URL 交给系统默认浏览器；Windows 上 MUST NOT 让 URL 被 `start` 当作窗口标题。

## Impact

- `src/foreground.rs`（`try_open`）、`src/webui_open.rs`（提示文案、启动参数纯函数、单测）、`xtask/src/e2e.rs`（dev 控制台段新增一步）、`README.md`（一行说明）。
- 无新依赖、无 CLI 旗标变化、无 API / 协议变化。`ak webui` 与 shell `open` 共用同一启动器，Windows 修复对三者同时生效。
- 本机没有 Windows / macOS：Windows 行为以跨平台单测锁定参数构造，真实打开仍待实机验证（沿用归档任务 4.2 / 4.3 的「待验证」口径）。
