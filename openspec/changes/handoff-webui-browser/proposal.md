## Why

系统守护以 root 运行时控制 socket 普通用户够不着，`ak webui` 只能经 sudo 调用；而 sudo
之后进程落在 root 的环境里——没有 Wayland、运行目录与会话总线，`HOME` 指向 `/root`，
默认浏览器解析成 root 的那一个。于是用户明明坐在图形会话前，「一条命令进入控制台」
却要么打不开、要么以 root 身份打开了另一个浏览器。

## What Changes

- **提权调用时把浏览器启动交还给调用者**：euid 为 0 且调用来自非 root 用户（sudo 的
  `SUDO_UID`）时，root 只用于读取控制面状态与探测可达性；浏览器以调用者的 uid/gid
  在其桌面会话中经系统 launcher 打开。
- **调用者的会话环境从其终端取**：沿父进程链找到第一个非 root 祖先，读取它环境中的
  会话变量（白名单）；取不到时按 `/run/user/<uid>` 推导（运行目录、会话总线、Wayland
  socket）。身份类变量（`HOME` 等）取自 passwd，与受管程序的既有规则一致。
- **图形会话判定以调用者为准**：交还路径上不再看 root 自己的 `DISPLAY` /
  `WAYLAND_DISPLAY`，sudo 清掉它们不再导致「无图形会话」。
- **定位不到调用者的会话时不启动浏览器**，MUST NOT 退回以 root 启动：stdout 仍交付
  URL，stderr 一行 `ak: warning:` 提示手动打开，退出码 0。
- **其余路径行为不变**：无调用者可交还的 root（root 登录 shell、`su -`、systemd 单元、
  cron）、非 root 直接调用、`--print-url` / `--json` 两种输出模式、退出码与输出契约
  （URL 先于探测与启动、三种降级各一行提示且退出 0）均不变。
- 交互 shell 的 `open` 与 `ak webui` 共用同一启动器，自动获得同样的行为。
- **跨平台核对**：macOS 与 Windows 的提权启动需在对应平台实测（Windows 现有写法疑似把
  带引号的 URL 当作 `start` 的窗口标题）；本变更包含实测与按需修正的任务，规范条文
  不区分平台。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `control-plane`：「控制台打开命令」新增提权调用的交还规则——何时交还、以谁的会话
  判定图形环境、定位不到会话时不以 root 启动、无调用者时行为不变。
- `shell-client`：shell 的 `open` 追加同一交还规则（与 `ak webui` 共用实现）。

## Impact

- **CLI**：`src/webui_open.rs` 新增三个纯函数（调用者判定、会话环境提取、运行目录
  推导）与一个降权启动（经 `sudo -n -u '#<uid>' -- env … <launcher> <url>` 交还，
  附加组由 sudo 装好，不写 `unsafe`）；`src/main.rs` 的 `webui_cmd` 改为按路径计算 `gui`。
- **兼容性**：非提权路径逐字节不变；无配置字段变化、无新依赖。
- **测试**：单测覆盖判定、提取、推导与环境白名单；e2e 在可无密码提权时用伪 launcher
  断言「以调用者 uid 运行且带着调用者的会话变量」，不可提权时标记跳过。
- **已验证 / 未验证**：Linux 路径已在开发机上验证——root 降权到调用者并补齐会话变量后，
  默认浏览器解析为该用户所设（而非 root 的）；root 读不到用户的会话总线，所以环境只能
  取自终端进程或运行目录。macOS / Windows 未能验证。
