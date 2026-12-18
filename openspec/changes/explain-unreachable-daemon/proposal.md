# Proposal: explain-unreachable-daemon

## Why

控制面连不上守护时，客户端只按 errno 分三类提示；其中「端点不存在」一律只说「守护进程不可达」加一句 `is 'ak daemon' running?`。但缺省控制端点是**按当前 uid 推导**的（`/run/appkeeper/<uid>/ak.sock`）：本机明明有别的用户的守护在跑（root 的 `/run/appkeeper/0/`，目录 `0700`），普通用户看到的却是「守护没在跑」，既没提 uid 分层，也没人告诉他真正的出路。本次实测就是这个形态——`ak webui` 报 `daemon unreachable`，而 root 守护的控制台在 `127.0.0.1:9797` 正常应答。

用户要求：连不上时**把真实原因讲清楚**。明确不做隐式拉起守护、不自动改连别的端点、不自动提权——诊断与提示是本变更的全部范围。

## What Changes

- 连接失败的原因提示按失败类别讲清「为什么连不上」，退出码与既有分类标记不变（不可达 / 权限不足 / 401 仍为 3；`is_unreachable` 仍只认「这个端点上没有守护」）：
  - **端点不存在**：说明该端点是否为按当前 uid 推导的缺省端点；本机若存在其他用户的控制端点目录（`/run/appkeeper/<其他 uid>/`），逐条列出属主 uid 与路径，并说明当前用户无权连接其端点；给出可执行出路（以该账户或提权执行、启动自己的守护、在配置里显式写 `[daemon] socket`）。
  - **端点文件存在但无人监听**（connection refused）：说明可能是守护退出后留下的陈旧端点，重新启动守护会清理并重新绑定。
  - **权限不足**：保留既有「属主与当前用户不一致 + 需要更高权限」，补一条可执行的提权示例（`sudo ak webui`，浏览器仍交还调用者）。
  - **`tcp://` 连接被拒**：说明该 `host:port` 上没有守护在监听，提示核对 `[daemon] socket`。
- 诊断只读元数据（列目录、`stat`）：MUST NOT 尝试连接他人端点、MUST NOT 读取他人配置或日志、MUST NOT 隐式拉起守护、MUST NOT 自动改连其他端点、MUST NOT 自动提权；提示 MUST NOT 声称他人守护「正在运行」——只能陈述可观测事实（端点目录存在、属主是谁）。
- 端点形态细节仍只出现在传输模块：新增「枚举本机其他用户的端点目录」的只读能力并返回结构化结果，上层不拼原始路径、不判断形态。
- 跨平台：unix 扫描 `/run/appkeeper`（父目录 `0755` 可列；不可读时退化为现有文案）；Windows 命名管道不做扫描，保持现有文案。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `control-plane`: 「控制面连接失败的错误区分」——在既有三类之外，补上端点不存在时的 uid 分层说明与其他用户端点的存在、陈旧端点、`tcp://` 无人监听三类原因提示，并写明不做隐式拉起 / 自动改连 / 自动提权。`ak webui`、`ak ps`、`ak start` 等全部控制面动词共用这一路径，无需逐个改规范。

## Impact

- `src/transport.rs`（枚举其他用户端点目录的只读能力与单测）、`src/client.rs`（`connect_error` 的分类与文案）、`xtask/src/e2e.rs`（不可达文案的断言更新与新增场景）、`README.md`（一句说明，可选）。
- 无新依赖、无 CLI 旗标变化、无 API / 协议变化、退出码不变；`ps --all` 的离线降级判定（`is_unreachable`）语义不变。
- 本机无 Windows：Windows 分支保持现状、不新增扫描，命名管道形态的原因提示未实机验证。
