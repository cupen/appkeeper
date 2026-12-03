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
- [ ] 3.3 在具备委派的隔离 Linux 环境验证 `cpu.max`、`memory.max`、进程树继承、内存超限后的既有退出/重启行为及普通用户/root 两种实际可用部署形态；不满足条件的场景在报告中明确标为未执行

## 4. 生命周期与回归

- [x] 4.1 将沙箱句柄接入 `ManagedProgram` 的启动、退出、stop 和 apply 替换清理路径；测试进程树退出后资源删除、清理失败告警、未配置及空沙箱不创建资源
- [x] 4.2 增加 xtask e2e 沙箱场景：配置校验、文件允许/拒绝、日志落盘、资源组继承、apply 生效、stop 清理与能力缺失拒绝；运行 `cargo run -p xtask -- e2e --no-browser` 并记录环境限制
- [ ] 4.3 运行 `cargo test --workspace`、Linux release 构建和 Windows 目标检查（环境缺少目标时明确记录），确认原有进程/服务测试不回归

## 5. 文档与交付

- [x] 5.1 在 README 和示例配置记录 `sandbox = { cpu, mem, file }`、三态省略语义、动态库白名单示例、cgroup 委派要求、非 Linux 拒绝与非目标；以完整 TOML 示例运行 `ak validate`
- [x] 5.2 在文档明确 Landlock 元数据/继承 fd/网络边界及“可信程序影响面限制”定位，运行 `openspec validate add-process-sandbox --strict` 确认规格与实现任务一致
