# Design

## Context

- `src/client.rs::connect_error` 按 errno 分三类：`PermissionDenied` → `DENIED`；`NotFound` / `ConnectionRefused` / `ConnectionReset` → `UNREACHABLE`（`endpoint` + `cause` + `is 'ak daemon' running?`）；其他 → `UNREACHABLE` 无 hint。三个标记串（`daemon unreachable` / `control endpoint access denied` / `control endpoint rejected the credential`）被 `exit_code_of`（一律 3）与 `is_unreachable`（只认 `UNREACHABLE`，`ps --all` 的离线降级依赖它）消费。
- `src/transport.rs` 持有全部端点形态细节：`DEFAULT_ROOT = /run/appkeeper`、`DEFAULT_NAME = ak.sock`、根目录 `0755`、uid 目录 `0700`、socket `0600`；unix `Endpoint::default_path()` 为 `<root>/<uid>/ak.sock`，`owner_uid()` 走 `symlink_metadata`；`bind()` 已有「端点文件存在且无人应答就清理」的逻辑。
- 仓库约定（AGENTS.md）：传输形态细节只允许出现在一个模块里，上层不出现端点原始串、形态判断只走一个判定函数。
- 实测形态：root 守护的端点目录 `/run/appkeeper/0`（`0700`，属主 root）存在；普通用户能列 `/run/appkeeper`（`0755`）并 `stat` 该目录，但读不到目录内、连不上其 socket。

## Goals / Non-Goals

**Goals:**

- 让「端点不存在 / 端点文件在但无人监听 / 权限不足 / `tcp://` 无人监听」四类失败各自讲出可观测原因。
- 诊断能力封装在传输模块，客户端只消费结构化结果。
- 退出码、三个标记串、`is_unreachable` 语义保持不变。

**Non-Goals:**

- 不隐式拉起守护、不自动改连其他端点、不自动提权（用户已定）。
- 不扫描进程表（`/proc` 找 `ak daemon`）、不读他人配置或日志、不探测他人控制台端口。
- 不改 Windows 命名管道的提示，不新增 CLI 旗标。

## Decisions

### D1: 诊断放在传输模块，上层只拿结构化事实

新增只读能力（列出 `DEFAULT_ROOT` 下**属主不是当前 uid** 的端点目录，返回 `{uid, 目录路径, 其内端点文件是否可见}`）；`client.rs` 只消费结果，不拼路径、不判断形态。理由：符合「传输形态细节只在一个模块」的核心约定，Windows 分支也能给出空实现而不泄漏到上层。

备选：在 `client.rs` 里直接读 `/run/appkeeper` —— 违反约定，且形态判断会散到上层。否决。

### D2: 只陈述可观测事实，不推断「守护在跑」

目录存在 ≠ 守护在监听。提示只说「存在其他用户的控制端点目录（属主 uid N），当前用户无权连接其端点」。理由：非属主连接会被内核拒绝，无从得知对方是否在监听；断言运行态是猜测，且会误导用户。

备选：尝试 `connect()` 探测 —— 规范禁止连接他人端点，且等于对他人守护发起访问。否决。

端点文件本身也只按 `stat` 的结果分四种陈述：存在 / 目录可读但没有端点文件 / 目录不可读 / 其他错误——不把「读不到」说成「没有」，也不把「没有」说成「读不到」（实施中实测到这一歧义后补入）。

### D3: 「端点文件在但无人监听」单列一类

现有实现把 `ConnectionRefused` 与 `NotFound` 合并成同一句提示。改为：socket 文件存在但无人监听时，说明可能是守护退出后留下的陈旧端点，重新启动守护会清理并重新绑定（复用 `bind()` 既有清理语义，不新增删除逻辑）。判定用 `symlink_metadata` 存在性 + errno，不引入新依赖。

### D4: 权限不足保留 `DENIED`，只补一条可执行出路

保留属主 uid 与当前用户 uid 的对比与「需要更高权限」，补一条可执行的提权示例（`sudo ak webui`，浏览器仍交还调用者）。标记串不变，`is_unreachable` 仍为 false——`ps --all` MUST NOT 把「别人的守护」当成离线降级。

### D5: `tcp://` 连接被拒单独提示

TCP 形态下 `ConnectionRefused` 的含义是「该 `host:port` 上没有守护在监听」，提示核对 `[daemon] socket`；不走 IPC 的陈旧端点文案。

### D6: 文案沿用「headline + 对齐的 key: value 行」

复用 `connection_error`；新增原因行只在读得到其他用户端点目录时出现。首行 `ak: error: daemon unreachable` 与退出码不变，按首行或退出码匹配的脚本与 e2e 断言不受影响。

### D7: Windows 不扫描

命名管道形态没有可枚举的兄弟端点目录，给出空实现、保持既有文案；在规范与任务里写明未实机验证。

## Risks / Trade-offs

- [提示变长、终端噪音] → 原因行仅在读得到其他用户端点目录时出现；读不到就退化为今天的两行文案。
- [`/run/appkeeper` 不存在或不可读（macOS、非标准安装）] → 扫描失败即空结果，行为与今天完全一致。
- [把「端点目录存在」读成「守护在跑」] → 文案只陈述目录与属主，规范明令禁止断言运行态，并配单测锁住。
- [既有单测 / e2e 断言整段文案] → 实施时逐条更新（tasks 3.1），同时保持首行与退出码不变。
- [Windows 未实机验证] → 不新增 Windows 行为，风险为零。

## Migration Plan

无迁移：纯提示增强，退出码、标记串、CLI 旗标与控制面协议均不变；回滚即还原文案与新增的只读枚举。

## Open Questions

无。行为口径已在 specs 增量中固定，函数名与行数等实施细节在 tasks 里定。
