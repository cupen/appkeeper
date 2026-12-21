# Tasks

## 1. 传输模块：其他用户端点目录的只读枚举

- [x] 1.1 `src/transport.rs` 新增只读能力：unix 上列出 `DEFAULT_ROOT` 下属主**不是**当前 uid 的端点目录，返回结构化结果（属主 uid、目录路径、其内端点文件是否可见）；根目录不存在或不可读时返回空；非 unix 返回空。全程只 `read_dir` / `metadata`，MUST NOT 连接任何端点、MUST NOT 读他人配置或日志；验证：`cargo test -p appkeeper transport` 通过
- [x] 1.2 为 1.1 补单测：临时目录构造「当前 uid 目录 + 其他 uid 目录并存」「根目录不存在」「根目录不可读」三种情形，断言返回结构与空结果语义；验证：新增单测在 `cargo test -p appkeeper transport` 中通过

## 2. 客户端：按失败类别讲清原因

- [x] 2.1 `src/client.rs` 的 `connect_error` 拆分「端点不存在」与「端点文件存在但无人监听」：前者说明该端点是否按当前 uid 推导的缺省端点，并在读得到其他用户端点目录时逐条列出属主 uid 与路径、说明当前用户无权连接其端点、给出出路（以该账户或提权执行 / 启动自己的守护 / 在配置里显式写 `[daemon] socket`）；后者说明可能是守护退出后留下的陈旧端点、重新启动守护会清理并重新绑定；`tcp://` 连接被拒给出「该地址上没有守护在监听 + 核对 `[daemon] socket`」；首行标记串与退出码不变；验证：`cargo test -p appkeeper client` 通过
- [x] 2.2 权限不足分支保留 `DENIED` 标记与「属主 uid / 当前用户 uid」对比，补一条可执行的提权示例（`sudo ak webui`，浏览器仍交还调用者）；补单测断言 `exit_code_of` 仍为 3、`is_unreachable` 对他人端点仍为 false（`ps --all` 不得把它当离线降级）；验证：`cargo test -p appkeeper client` 通过
- [x] 2.3 提示只陈述可观测事实：单测断言文案不含「正在运行」一类运行态断言，且实现中不出现对他人端点的 `connect()`；验证：`cargo test -p appkeeper client` 通过
- [x] 2.4 README 补一句：连不上守护时提示会说明原因（缺省端点按 uid 推导、本机其他用户的端点目录、陈旧端点）；验证：文档描述与 2.1 的单测断言一致

## 3. 端到端验收

- [x] 3.1 更新受影响的 e2e 断言（离线 `ak webui` / `ak ps` / `ak config --reload` / `ak remove` 等），保持首行 `ak: error: daemon unreachable` 与退出码 3 不变；验证：`cargo run -p xtask -- e2e --no-browser` 通过
- [x] 3.2 新增 e2e 场景：缺省端点缺失且存在其他 uid 的端点目录时执行 `ak webui`，断言退出码 3、原因行列出对方 uid 与路径、未拉起守护、未打印 URL、未尝试连接对方端点；无法构造他人属主目录的环境（非 root）以 1.2 的单测为准并在该步显式 skip；验证：`cargo run -p xtask -- e2e --no-browser` 通过并输出该步（或 skip 原因）

## 4. 集成回归

- [x] 4.1 `cargo test --workspace`、`cargo build`、`cargo fmt --all --check` 全绿，且 `git diff --stat Cargo.toml Cargo.lock` 为空（无新依赖）；验证：三条命令均退出 0

## Workflow follow-up

- 在 Windows 实机跑一次命名管道形态的离线提示（本变更不新增 Windows 行为，结论写进归档说明）。
- 归档前执行 `openspec validate --specs`，然后 `openspec archive explain-unreachable-daemon --yes`。
