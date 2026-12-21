# Tasks

## 1. 进程树核心（platform + ManagedProgram）

- [x] 1.1 在 `src/platform.rs` 增加 Unix `group_alive(pgid)`（`kill(-pgid, 0)`，`ESRCH` 为假）与 Windows `JobHandle::terminate` / `wait_empty(timeout)`；用单测验证真实子进程组退出后探针翻假、含孙进程时为真，Windows 路径至少编译通过并补纯逻辑/条件测试
- [x] 1.2 重写 `ManagedProgram::stop`：对整组 SIGTERM，循环等待直接子进程回收且组空（预算 `stop_timeout`），到期 `killpg(SIGKILL)` + `child.kill()` 后等待组空封顶 5s（超时告警继续）；删除 `stops_by_pid` 分支；用单测覆盖「直接子进程先退、孙进程仍活不提前返回」「忽略 TERM 的孙进程被强杀且等空」「正常快速退出不等待满预算」
- [x] 1.3 在 `finish_child` 自然退出路径加入残留组/job 清理（先探是否非空，非空按 TERM→等空→KILL→等空、Windows terminate+wait_empty），随后再判终态/重启；单测覆盖自然退出后孙进程被清理、重启前旧孙进程已消失
- [x] 1.4 验证守护形态不回归：`cargo test -p appkeeper --lib program:: supervisor::` 与现有 `compose`/shutdown 时序用例全绿；更新受影响的 stop 时序断言（不改变产品语义）

## 2. log.file 配置与解析

- [x] 2.1 在 `src/config.rs` 为 `LogOptions` 增加 `file: Option<bool>`（逐字段分层合并、内联/section 等价、非布尔校验拒绝、`file=false` 与轮转键并存被接受）；在 `HostPolicy` 增加 `default_log_file`（daemon `true` / dev `false`），把生效值带入程序解析结果；配置单测覆盖分层覆盖、默认值、非法类型拒绝
- [x] 2.2 移除 `ignores_log_table` 解析标志与 `src/main.rs` 的“log 表被忽略”提示，更新相关配置单测（含 `max_size`/`keep` 在 dev 不再提示）

## 3. 日志管道统一与 dev 落盘

- [x] 3.1 按程序生效的 `log.file` 选择 `FileSink`（`true` → `Disk{log_dir,max_size,keep}`，`false` → `None`）；dev 的 `log_dir` 解析为 `{声明文件所在目录}/.appkeeper/logs/`，仅在 `file=true` 且写文件时创建，不触碰 daemon `log_dir`；保持 daemon 默认落盘与目录解析不变；`cargo test -p appkeeper --lib pump:: config::`
- [x] 3.2 让 dev 所有形态把输出送入 pump（ring/速率），并验证 `log.file=true` 写盘+轮转、`log.file=false` 不创建文件不轮转；在 `tests/foreground_dev.rs` 增加用例：默认零文件、`file=true` 写 `{声明目录}/.appkeeper/logs/{name}.out.log` 并触发 `.1.gz` 轮转、daemon `log_dir` 无变化
- [x] 3.3 验证 webui 日志视图在 dev 下可用（ring 查询与 follow），确保与落盘无关；更新/补充 dev 控制台日志相关测试（`cargo test -p appkeeper --test foreground_dev` 及 xtask 中 DC 日志断言）

## 4. SpawnMode 收敛与单程序双形态（pty / 管道）

- [x] 4.1 引入 `portable-pty` 依赖（`Cargo.toml`/`Cargo.lock`）；抽象子进程句柄（`try_wait`/`kill`/`id`/退出状态提取）以同时承载 `std::process::Child` 与 pty child；保持 `ExitOutcome`/退出码处理不变；`cargo check` 通过
- [x] 4.2 收敛 `SpawnMode` 为 `Daemon | DevSingle | DevPrefixed`（删除 `DevDirect`/`DevCaptured` 与 `own_process_group`/`stops_by_pid` 旧分支），`DevSingle` 在 spawn 时按 `ak dev` 的 stdin/stdout 是否均为终端选择 pty 或管道；非终端形态 ⇒ stdin 继承、stdout/stderr 管道 + 独立进程组 + `EchoMode::Raw`；多程序保持管道 + 前缀 + 独立组且不再按 `--no-webui` 切形态
- [x] 4.3 实现终端形态：pty pair 启动子进程为独立 session/进程组（Unix 保留现有 `pre_exec` 限制链：身份/umask/landlock/cgroup；Windows 用 ConPTY + Job 关联）；`ak dev` 置终端非规范无回显（保留 `ISIG`）、转发 stdin 字节与 `SIGWINCH` 尺寸、master 输出原样写回终端并进 pump；退出与错误路径恢复终端 termios；单测/集成测试验证子进程 `isatty(stdin/stdout)` 为真、窗口尺寸透传、沙箱/身份限制在 pty 形态仍生效

## 5. 信号转发与整树停机

- [x] 5.1 在 dev 信号入口先向活着的程序进程组转发 `SIGINT`/`SIGQUIT`，再记录信号并 `request_shutdown`；确保重复信号幂等与既定 `stop_timeout` 不变；`cargo test -p appkeeper --lib foreground::`
- [x] 5.2 更新并补齐 `tests/foreground_dev.rs`：pty 形态下 Ctrl+C 经 ak 转发 SIGINT、孙进程忽略 INT/TERM 时 ak 等到超时强杀并确认无存活后代后才以 130 退出；自然退出残留清理；非 tty 直通保持 `isatty=false` 与退出码透传；多程序逆序整树停机；`repeated_signals_are_idempotent` 仍通过

## 6. 端到端验收与文档

- [x] 6.1 更新 `xtask/src/e2e.rs` 的 dev 段（DC 用例与进程形态相关的 CLI 断言）：单程序默认零落盘、`log.file=true` 项目内日志与轮转、webui 日志查看、Ctrl+C 整树回收、`--no-webui` 下仍可 pty 运行；`cargo run -p xtask -- e2e --no-browser` 通过
- [x] 6.2 更新文档：`README.md` / `AGENTS.md`（dev 输出形态、`log.file` 开关与 `.appkeeper/logs` 位置、进程树等待语义）、`ak dev --help` 文本；检查 `src/main.rs` 帮助/示例中“不落盘”表述一致
- [x] 6.3 全量验证：`cargo fmt --all --check`、`cargo test --workspace`、`cargo run -p xtask -- e2e`（含浏览器段，必要时 `--no-browser` 并在报告中说明）；Windows 目标至少 `cargo check --target x86_64-pc-windows-msvc`（或由 CI windows job 验证）覆盖 `platform`/`webui_open`/pty 分支编译

## Workflow follow-up

- 与在途 `byte-budget-log-buffer` 合并 `configuration` 的 `log` 字段清单（`file` + `buffer_size`）与 `app 配置` requirement；两者归档时按依赖顺序合并并重跑 `openspec validate --specs`。
- 完成后按仓库流程归档本 change 并更新 `tests/README.md` 覆盖清单。
