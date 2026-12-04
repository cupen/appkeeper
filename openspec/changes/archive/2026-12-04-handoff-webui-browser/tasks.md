## 1. 判定与环境构造（纯函数）

- [x] 1.1 调用者判定：把「euid + 环境变量表 → 是否交还、目标 uid / gid / 用户名」抽成纯函数，只认 sudo（euid 为 0 且 `SUDO_UID` 非 0）；验证：单测覆盖 非提权、root 无 `SUDO_UID`、`SUDO_UID` 为 0、有效 `SUDO_UID` 四种输入
- [x] 1.2 会话环境提取：纯函数「父进程链快照（pid、uid）+ 各进程 environ 文本 → 白名单会话变量」，停在第一个非 root 祖先；验证：单测用构造的链与 environ 断言只取白名单键、越过 root 祖先、链断裂或 environ 不可读返回 None
- [x] 1.3 运行目录兜底：纯函数「目录清单 + root 环境保留的图形变量 → 会话变量」；验证：单测覆盖 有 bus 与 wayland socket、只有 wayland socket、目录不存在 三种输入
- [x] 1.4 Linux 上读取进程链与 environ（`/proc`）；验证：单测在本机断言能读出自身父进程的 uid 与环境，无 `/proc` 的平台跳过

## 2. 降权启动与分派

- [x] 2.1 降权启动器：launcher 先按调用者的 `PATH` 解析成绝对路径（缺失用固定缺省值，只接受普通文件），再经 `sudo -n -u '#<uid>' -- env <会话变量> <launcher> <url>` 交还，附加组由 sudo 装好；环境以 `env_clear()` 清空后只传白名单会话变量；验证：单测断言交还路径的 argv 构造，非 root 路径注入伪 launcher 断言子进程收到注入的环境与 URL 参数、uid 不变；不写 `unsafe`
- [x] 2.2 按路径分派启动：交还路径走降权启动，其余走既有启动器；验证：单测断言分派对 非提权、root 无调用者、交还且定位成功、交还但定位失败 四种路径各给出预期动作
- [x] 2.3 `webui_cmd` 与 shell `open` 的图形会话判定改为按路径计算：交还路径以定位结果为准；验证：单测断言「root 环境无图形变量而调用者终端有」时判定为有图形会话

## 3. 降级与提示

- [x] 3.1 定位不到调用者会话的降级：不启动浏览器、不退回以 root 启动，stdout 照常交付 URL，stderr 一行 `ak: warning:` 点名调用者与原因，退出 0；验证：单测断言提示恰为一行、前缀正确、未调用启动器
- [x] 3.2 既有「无图形会话 / 探测失败 / 启动失败」三条路径的文案与退出码不变；验证：既有 `webui_open` 单测全绿

## 4. 端到端与跨平台核对

- [x] 4.1 e2e（可无密码提权时）：经一个不退化为直接 exec 的中间 shell 注入伪造的 `WAYLAND_DISPLAY`、`XDG_RUNTIME_DIR` 与指向伪 `xdg-open` 的 `PATH`，执行 `sudo -n ak webui`；断言伪 launcher 记录到调用者的 uid、注入的会话变量与 stdout 上的同一 URL，且未打开真实浏览器；不可提权时标记跳过；验证：`cargo run -p xtask -- e2e` 通过并输出该步的运行或跳过状态
  - 已实跑（W6e，本机 `sudo -n` 可提权）；无密码提权不可用或 harness 本身为 root 时打印 skip
- [ ] 4.2 macOS 实测：`sudo ak webui` 是否在调用者会话里打开；若不是，改为 `launchctl asuser <uid> open <url>` 并复测；验证：macOS 上的实测记录（命令与观察到的行为）；没有 macOS 环境时在任务里注明「待 macOS 验证」并保持该平台行为不变
  - 待 macOS 验证
- [ ] 4.3 Windows 实测：`ak webui` 是否打开默认浏览器；若 `start` 把带引号的 URL 当作窗口标题，改为 `start "" "<url>"` 并复测；验证：Windows 上的实测记录；没有 Windows 环境时同上注明
  - 待 Windows 验证
- [x] 4.4 文档：README 与 AGENTS.md 的 `ak webui` 一行补充「经 sudo 调用时浏览器在调用者的桌面打开」；验证：文档中的命令可直接复制执行

## 5. 收尾

- [x] 5.1 回归：`cargo test -p appkeeper` 与 `cargo run -p xtask -- e2e` 全绿；验证：命令输出
- [x] 5.2 `openspec validate handoff-webui-browser --strict` 通过，实现与 delta 规范逐条对齐，无未实现的 SHALL；验证：校验输出与人工对账记录
