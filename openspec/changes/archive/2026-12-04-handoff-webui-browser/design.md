## Context

动机见 proposal.md「Why」。与本设计相关的现状：

- `ak webui` 的实现在 `src/webui_open.rs`：`plan()` 是纯函数，决定一切输出；`execute()`
  负责可达性探测与浏览器启动。launcher 按平台取：Linux 及其它 Unix 用 `xdg-open`，macOS
  用 `open`，Windows 用 `cmd /C start`。交互 shell 的 `open` 共用同一启动器。
- 图形会话判定只读当前进程自己的 `DISPLAY` / `WAYLAND_DISPLAY`。
- 本地 IPC 形态的控制 socket 以属主为准入：root 守护的 socket 普通用户连不上，所以
  `ak webui` 只能经 sudo 调用。
- 开发机实测（GNOME Wayland，sudo 默认 `env_reset`）：
  - sudo 之后 root 的环境里 `DISPLAY`、`XDG_CURRENT_DESKTOP` 保留，`WAYLAND_DISPLAY`、
    `XDG_RUNTIME_DIR`、`DBUS_SESSION_BUS_ADDRESS` 被清空，`HOME` 指向 `/root`；
  - root 眼里的默认浏览器是 Epiphany，而用户设的是 Chrome；
  - 进程链是 `ak(root) ← sudo(root) ← zsh(user)`，第一个非 root 祖先的 environ 带着
    完整的桌面会话变量；
  - root 降权到调用者并补齐会话变量后，默认浏览器解析为用户所设的 Chrome；
  - root 经 D-Bus 读不到用户的 user manager 环境：`systemctl --user --machine=` 报
    `Transport endpoint is not connected`，直接连会话总线被拒。
- 受管程序的身份切换先例在 `program.rs`：附加组在 fork 前取好，`pre_exec` 内按
  `setgroups → setgid → setuid` 切换，身份环境只填配置未显式设置的键。这套做法必须写
  `unsafe`，本变更不采用，原因见 D6。

## Goals / Non-Goals

**Goals:**

- 经 sudo 调用时，浏览器在调用者的桌面会话里以调用者身份打开，默认浏览器是调用者
  所设的那个。
- 非提权路径、两种输出模式、退出码与输出契约逐字节不变。
- 判定与环境构造都是纯函数，不开浏览器即可单测。

**Non-Goals:**

- 不改变控制面的准入模型（不让普通用户直连 root 守护的 socket）。
- 不在非 root 调用中隐式提权。
- 不为「root 自己的图形会话」改变行为。
- 除交还路径上必然存在的 sudo 外，不引入对 systemd、setpriv 等外部工具的运行期依赖，
  也不写 `unsafe`。

## Decisions

### D1 交还，而不是反向提权

- 经 sudo 调用时由 root 进程降权启动浏览器；不让普通用户的 `ak webui` 自己调 sudo
  去取状态。
- 理由：用户已经显式提权，交还只是把权限收敛到必要的边界。
- 备选被否决：
  - 反向提权（用户侧命令自己 sudo）：一个今天退出 3 的命令会弹出口令提示，还要依赖
    sudo 对该二进制路径放行，与项目「不隐式拉起」的一贯立场相悖。
  - 控制面放开给受信任组（docker 式）：改的是准入模型，牵动传输层、配置与 Windows
    管道 DACL，远超本问题；何况能连控制面的人本来就能以 root 身份跑任意程序。
  - 指望 sudoers 的 `env_keep`：逐主机配置，而且浏览器仍以 root 启动（错误的配置
    目录、浏览器沙箱告警、留下 root 属主的文件）。

### D2 调用者判定只认 sudo

- 交还条件：euid 为 0，且 `SUDO_UID` 解析为非 0 的 uid。`SUDO_USER` 用于取 passwd
  身份，缺失时按 uid 反查。
- doas 的 `DOAS_USER`、pkexec 的 `PKEXEC_UID` 本机无法验证，不纳入；它们落到「无调用
  者可交还」的既有路径。判定函数以环境变量表与 euid 为输入，日后要加只是多一个分支。
- 备选被否决：按「euid ≠ 实 uid」泛化判断（setuid 安装形态）——本项目没有这种安装
  形态，只会多出一条未验证的分支。

### D3 会话环境取自调用者的终端，运行目录作兜底

- 首选：沿父进程链（`/proc/self/stat` 的 ppid）向上找到第一个 uid 非 0 的祖先，读它的
  `/proc/<pid>/environ`，只取白名单键：`DISPLAY`、`WAYLAND_DISPLAY`、`XDG_RUNTIME_DIR`、
  `DBUS_SESSION_BUS_ADDRESS`、`XDG_CURRENT_DESKTOP`、`XDG_SESSION_TYPE`、
  `XAUTHORITY`、`PATH`。实测这正是调用者敲 sudo 的那个终端，变量齐全。
- 兜底（链上没有非 root 祖先，或 environ 不可读）：`XDG_RUNTIME_DIR` 取
  `/run/user/<uid>`（须存在且属主为该 uid），会话总线取其下的 `bus`（socket 存在时），
  `WAYLAND_DISPLAY` 取该目录下第一个 `wayland-*` socket；`DISPLAY`、
  `XDG_CURRENT_DESKTOP`、`XDG_SESSION_TYPE` 沿用 root 环境里 sudo 保留下来的值。
- 两条路都取不到 `DISPLAY` 与 `WAYLAND_DISPLAY`，即视为「定位不到会话」。
- 不采纳整个 environ：调用者的其余变量（含密钥）不该由一个 root 进程转发。
- 备选被否决：读用户级 systemd 管理器的环境块（内容最权威）——root 两条路都走不通，
  见 Context。

### D4 图形会话判定按路径分流

- 交还路径：`gui` 等于「成功定位到调用者的会话」，不再读 root 自己的
  `DISPLAY` / `WAYLAND_DISPLAY`。
- 其余路径沿用既有判定。`plan()` 保持纯函数，调用方按路径算出 `gui` 后传入。
- 备选被否决：把调用者的变量注入 root 自己的环境再走原判定——会让后续逻辑误以为
  root 处在图形会话里。

### D5 定位不到会话时不退回 root 启动

- 交还路径上定位失败等同于「浏览器启动失败」降级：URL 照常交付，stderr 一行
  `ak: warning:`，退出 0。
- 理由：既然已知调用者是非 root 用户，以 root 开浏览器一定是错的（错的配置目录、错的
  默认浏览器），不如明确提示手动打开。
- 既有的「无图形会话」文案描述的是 root 自己的环境，这里不适用；单独一条文案点名
  调用者与原因。

### D6 降权启动借 sudo 交还，不写 `unsafe`

- 交还路径只可能经 sudo 进入（判定依据就是 `SUDO_UID`），所以这条路径上 `sudo` 必然
  存在。root 不自己切换身份，而是执行
  `sudo -n -u '#<uid>' -- env <会话变量> <launcher> <url>`：附加组、主组与用户由 sudo
  按它自己的规则装好，会话变量经 `env` 显式传入。`-n` 保证绝不交互。
- launcher 在调用前按调用者的 `PATH` 解析成绝对路径（缺失用固定缺省值，只接受普通
  文件）。即使 `PATH` 指向调用者自己目录里的 launcher，它也只以调用者身份运行，不构成
  提权：sudo 先降权，launcher 后执行。
- 子进程环境以 `env_clear()` 清空后再交给 sudo；调用者的其余变量（含密钥）不转发。
  `HOME` 等身份变量同样经 `env` 传入。
- 实测（开发机）：root 执行 `sudo -n -u '#1000' -- env … /usr/bin/id` 得到
  `uid=1000 gid=1000 groups=1000,150,962`，注入的 `WAYLAND_DISPLAY`、
  `XDG_RUNTIME_DIR`、`HOME` 原样到达，无需口令。
- 备选被否决：
  - `pre_exec` 身份切换（原方案，与受管程序同一做法）：必须写 `unsafe`。
  - 稳定版 std 的 `uid()` / `gid()`：会把附加组清空，调用者丢掉组权限（例如
    `/dev/dri` 的渲染组）。
  - 引入 `nix` 并让 `ak` 自身降权后再 spawn：多一个依赖，而且 shell 的 `open` 会把
    整个 root shell 一并降权。
  - `setpriv` / `run0`：引入这条路径上并不必然存在的外部工具。

### D7 macOS 与 Windows 的提权启动

- macOS：交还时经 `launchctl asuser <uid> open <url>`，这是 root 面向指定用户图形会话
  的标准途径；`launchctl` 不可用按「定位不到会话」处理。本机无 macOS，未验证。
- Windows：现有写法 `cmd /C start "<url>"` 疑似把带引号的 URL 当作 `start` 的窗口标题
  （`start` 把首个带引号的参数当标题），结果是开出一个新的控制台窗口而不是浏览器。
  先实测；若属实改为 `cmd /C start "" "<url>"`。Windows 上没有 sudo，不涉及交还。

## Risks / Trade-offs

- [父进程链被截断（`sudo -i` 之后再执行、脚本里嵌套调用），首选来源失效] → 兜底到运行
  目录推导；仍失败则明确提示，不以 root 启动。
- [`/proc/<pid>/environ` 反映的是进程启动时的环境] → 终端里后来才 `export` 的图形变量读
  不到；登录会话的变量在终端启动前就已就位，实际不受影响。
- [引导 URL 出现在以调用者身份运行的 launcher 参数里] → 调用者就是敲 sudo 的人，本来
  就能从 stdout 读到同一 URL，不扩大暴露面。
- [sudoers 策略不允许 root 以 `-u` 切到调用者（极少见）] → `sudo -n` 直接以非 0 退出，
  落到「启动失败」的既有降级：URL 照常交付、一行提示、退出 0。
- [降权后 launcher 的退出码语义与 root 下不同] → 同样由「启动失败」的既有降级覆盖。
- [macOS 与 Windows 路径未在开发机验证] → 以任务形式在对应平台实测，实测前不宣称修复。

## Open Questions

- 是否把 doas（`DOAS_USER`）与 pkexec（`PKEXEC_UID`）纳入调用者判定？不影响规范、方案
  与任务拆分，等有对应环境可验证时再加。
