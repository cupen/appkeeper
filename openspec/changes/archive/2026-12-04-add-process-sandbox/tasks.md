## 1. 配置与解析模型

- [x] 1.1 在 `src/config.rs` 增加 `SandboxRaw`/`SandboxSpec` 与 `file` 规则模型，接入 `ProgramRaw`、`ResolvedProgram` 和 `def_hash`；用单元测试验证省略、`{}`、单项配置、`file = []` 的区别以及哈希变化
- [x] 1.2 实现 CPU/内存校验、内联表与 section 等价解析、未知字段和默认层拒绝；运行 `cargo test --bin ak config::`，覆盖零/负/非有限 CPU、大小单位、未知网络字段及重复写法
- [x] 1.3 实现绝对目录、存在性、目录类型、`:r`/`:rw`、重复路径合并校验，非 Linux 显式拒绝 `sandbox`；用临时目录测试所有合法/非法形态，并做非 Linux 条件编译测试

## 2. Landlock 文件隔离

- [x] 2.1 新建 `src/sandbox.rs` 与 Landlock 子模块，按所需 ABI 实现 syscall、结构和权限常量，fork 前完成目录规范化与 `O_PATH` 描述符准备；用布局/常量单测与规则合并测试验证实现不依赖宿主机头文件
- [x] 2.2 实现 ABI 探测、规则集创建、`no_new_privs` 与 exec 前 `landlock_restrict_self`，子进程失败可传递父进程；在支持 Landlock 的 Linux 环境测试白名单外拒绝、`r`/`rw`、嵌套覆盖、`file = []`、子进程继承及 stdout/stderr 日志

## 3. cgroup 资源限制

- [x] 3.1 实现 cgroup v2 路径发现、控制器能力检查、叶子组创建和 CPU/内存限额序列化；以临时目录模拟层级，测试路径推导、控制器缺失、不可写路径、非法数值及不修改上层 `cgroup.subtree_control`
- [x] 3.2 以预打开的 `cgroup.procs` 在 exec 前原子加入进程，替代会与 `Command::spawn` 死锁的阻塞父子握手；失败时回收子进程并清理资源；测试成功、Landlock 失败、cgroup 写入失败均不执行用户命令，阻塞握手超时因方案替换不适用
- [x] 3.3 在具备委派的隔离 Linux 环境验证 `cpu.max`、`memory.max`、进程树继承、内存超限后的既有退出/重启行为及普通用户/root 两种实际可用部署形态；不满足条件的场景在报告中明确标为未执行
  - 注（2026-12-03，非 root 实测，内核 7.3 + systemd 262）：**拒绝路径通过**——缺 `cpu` 控制器或父组未开 `+memory` 时，程序在 exec 前被拒，错误指明控制器与路径，无业务进程运行，临时叶子组已清理
  - 注（同日）：**限额生效的正路径在本机不可达**。叶子组建在 daemon 自身 cgroup 之下，而内核不允许已装载进程的 cgroup 再分发控制器，也不允许进程迁入已分发的 cgroup（均为 `Device or resource busy`）；`Delegate=` 用户 scope、用户 service、手工无进程分发组三种布局下真实二进制都在同一点拒绝。实测可行的布局是叶子组与 daemon cgroup 同级、挂在无进程的分发组下。`cpu.max`/`memory.max` 生效、进程树继承、内存超限与重启行为均未执行；root 形态未执行

  - 注（2026-12-04）：本任务依赖第 6 组（分支布局）；落地后按 6.8 重测
  - 注（2026-12-04，第 6 组落地后）：**非 root 真实生命周期通过**。`cargo run -p xtask -- e2e --no-browser`（213.4s，`ACCEPTANCE E2E PASSED`）在 `user.slice/user-1000.slice/user@1000.service/ak-sandbox` 下真实执行：叶子组挂在分支下、`cpu.max`/`memory.max` 写入并读回、派生进程与父进程同组、内存超限后进程被 SIGKILL（exit signal 9）并按 `restart = "always"` 重启（total_exits 7）、stop 后叶子清理、daemon 退出后空分支被删除（日志 `branch cleaned`）。root / `system.slice` 落点形态未执行，标记为未执行

## 4. 生命周期与回归

- [x] 4.1 将沙箱句柄接入 `ManagedProgram` 的启动、退出、stop 和 apply 替换清理路径；测试进程树退出后资源删除、清理失败告警、未配置及空沙箱不创建资源
- [x] 4.2 增加 xtask e2e 沙箱场景：配置校验、文件允许/拒绝、日志落盘、资源组继承、apply 生效、stop 清理与能力缺失拒绝；运行 `cargo run -p xtask -- e2e --no-browser` 并记录环境限制
- [x] 4.3 运行 `cargo test --workspace`、Linux release 构建和 Windows 目标检查（环境缺少目标时明确记录），确认原有进程/服务测试不回归
  - 注（2026-12-03，2026-12-04 更新）：`cargo test --workspace` 退出 0（626 + 64 + 2 + 3 通过，0 失败；另有 39 个默认 `#[ignore]` 未执行）；Linux release 构建通过。Windows 目标检查**失败**：直接 `cargo check --target x86_64-pc-windows-gnu` 因本机未装该目标的标准库而无法开始；改用本机 `rustc-src` 以 `-Zbuild-std` 构建标准库后检查可以运行，在 `src/service.rs:868` 报 E0599——`transport::Endpoint` 没有关联函数 `default_name`（编译器只列出 `parse`、`default_endpoint`，并提示相似名 `default_path`）。该调用由 2026-11-12 的 `37819e3` 引入，`transport.rs` 与 `service.rs` 自 sandbox 合入前（`6d3ebef`）未被改动，失败与本变更无关；但本任务的门禁未满足，保持未勾
  - 注（同日）：额外运行默认 ignored 的真实 daemon 集成套件（`tests/revamp_integration.rs --ignored`）为 6/24 通过；在 sandbox 合入前的 main（`6d3ebef`）上结果逐用例相同，属 2026-10-30 之后 CLI 改动遗留的陈旧用例，非本变更回归
  - 注（2026-12-04）：阻塞点已修——在 `src/transport.rs` 为 outer `Endpoint` 增加 `#[cfg(windows)] pub fn default_name()`，委托到 `platform::Endpoint::default_name()`，`src/service.rs:868` 调用不变、Unix 行为不变、无新增 `unsafe`。复跑 `RUSTC_BOOTSTRAP=1 CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=/usr/sbin/x86_64-w64-mingw32-gcc cargo check --workspace --target x86_64-pc-windows-gnu -Zbuild-std=std,panic_abort`：`Finished dev profile [unoptimized + debuginfo] target(s) in 19.45s`，`src/service.rs:868` 的 E0599 消失，整个目标**检查通过、无错误**（仅 23 条既有未使用项告警）。`cargo test --workspace` 退出 0（665 + 64 + 2 + 3 通过，0 失败；39 个默认 `#[ignore]` 未执行）；Linux release 构建此前已通过

## 5. 文档与交付

- [x] 5.1 在 README 和示例配置记录 `sandbox = { cpu, mem, file }`、三态省略语义、动态库白名单示例、cgroup 委派要求、非 Linux 拒绝与非目标；以完整 TOML 示例运行 `ak validate`
- [x] 5.2 在文档明确 Landlock 元数据/继承 fd/网络边界及“可信程序影响面限制”定位，运行 `openspec validate add-process-sandbox --strict` 确认规格与实现任务一致

## 6. 资源限额的分支布局（2026-12-04 追加，3.3 的前置）

- [x] 6.1 向上查找：把「从 daemon cgroup 的父级起，取第一个无成员进程、已启用 `cpu` 与 `memory`、可写的祖先」抽成纯函数，输入为各候选的路径、`cgroup.procs`、`cgroup.subtree_control` 与可写性，无合格者返回从近到远的逐级原因；验证：单测用临时目录伪造层级，覆盖最近祖先合格、跳过有进程的祖先、跳过缺控制器的祖先、不可写、全部不合格时的错误文案
- [x] 6.2 分支确保：在选中的祖先下创建或复用 `ak-sandbox`，幂等启用 `+cpu +memory`；分支内已有外来成员进程时拒绝并报告；每次建叶子前重新确保分支就绪；验证：单测覆盖首次创建、已存在且已启用、被外部删除后重建、含外来进程时拒绝
- [x] 6.3 叶子改挂分支下：`Cgroup::create_at` 的父级改为分支，既有的控制器检查、接口文件检查、限额写入与读回、`cgroup.procs` 预打开保持不变；只有声明了 `cpu` 或 `mem` 的程序才触发分支逻辑；验证：守护路径既有测试全绿，未声明资源限额的程序不创建分支
- [x] 6.4 分支清理：daemon 停止全部程序并回收叶子后尽力删除空分支，非空保留；验证：单测覆盖空分支被删、含退休叶子或其他 daemon 的叶子时保留
- [x] 6.5 拒绝信息：无合格祖先时逐级报告路径与原因（有成员进程 / 缺 `+cpu +memory` 并列出实际已有 / 不可写）；验证：单测断言错误文本
- [x] 6.6 README：把「要求 daemon 当前 cgroup 已委派 + `Delegate=cpu memory`」一段替换为分支规则说明——落点（系统服务 `system.slice/ak-sandbox`、用户级 daemon `user@<uid>.service/ak-sandbox`）、只写自建 cgroup、找不到时逐级报错、`Delegate=` 不再是必需条件；验证：文档说明与 6.1–6.5 的行为一致
- [x] 6.7 xtask e2e 的 cgroup 场景改用 6.1 的规则探测分支候选：可用时真跑 cgroup 生命周期（加入先于 exec、派生进程同组、限额读回、内存超限后的退出与重启、stop 清理与分支清理），不可用仍打印 NOT RUN 及逐级原因；验证：`cargo run -p xtask -- e2e --no-browser` 在本机走到真实生命周期分支
- [x] 6.8 重测 3.3（非 root，同一脚本）：限额生效、CPU 节流、进程树继承、内存超限后的退出与重启；root 形态仍不可测则记为未执行；验证：输出并入 3.3 的备注，通过后勾选 3.3
  - 注（2026-12-04）：非 root 实测通过，详见 3.3 备注。`cargo run -p xtask -- e2e --no-browser` 213.4s `ACCEPTANCE E2E PASSED`；限额写入并读回、派生进程同组、内存超限 SIGKILL（signal 9）后按 `always` 重启、stop 后叶子清理、daemon 退出后空分支删除（`branch cleaned`）均真实执行。root / `system.slice` 落点未执行，记为未执行
