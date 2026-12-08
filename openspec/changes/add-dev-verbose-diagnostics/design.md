# Design

## Context

`ak dev` 的两类输出来自不同地方：状态转移（starting / running / restarting / fatal）由 `src/foreground.rs` 的 `emit_transition` 直接 `eprintln!`；内部生命周期事件（start retry、退出、spawn 失败）走 `program.rs` 的 `log` 宏。后者在 `dev` 下没有任何 logger：`src/main.rs` 的 `dispatch` 明确把 `Cmd::Dev` 排除在 `env_logger` 初始化之外。于是 spawn 失败只有 `handle_failed_start` 里的 `error!`（被丢弃）与状态行里的重试次数，`last_exit_error()` 从未出现在用户可见输出里。

子进程本身的 stdout/stderr 已经可见：单程序 `SpawnMode::DevDirect` 继承终端，多程序 `DevPrefixed` 逐行加 `[名] ` 前缀。真正缺的是「进程没起来」的原因。

## Goals / Non-Goals

**Goals:**

- 不加任何旗标就能看到启动失败的原因（spawn 错误 / 退出码 / 信号）。
- `-v` / `-vv` 能打开 appkeeper 自身的生命周期与 spawn 计划日志。
- 不改变 `ak dev` 的零落盘契约、退出码与子进程输出转发方式。

**Non-Goals:**

- 不把子进程输出改成落盘（那属于守护形态与 `ak log`）。
- 不给全局 `ak` 加 `-v`，也不改 `daemon.log_level`。
- 不在默认输出里打印 env（可能含凭据）；spawn 计划只记 command / args / work_dir。

## Decisions

### D1：失败原因放进状态行，而不是只靠 logger

`emit_transition` 在处理 `Backoff` / `Fatal` 时读取 `ManagedProgram::last_exit_error()` 与 `last_outcome()`：

- spawn 失败（`last_exit_error` 为 `Some`）→ `[名] restarting (spawn error: ...)`；
- 子进程在 `startsecs` 内退出 → `[名] restarting (exit code N)` / `(signal N)`；
- 进入 fatal → 在 `fatal: start failed N 次 (budget M)` 后追加同一原因；依赖不可用的 fatal 已自带原因，不重复。

理由：这是用户每天看的输出，错误可见性不应依赖旗标；logger 只负责更细的内部事件，避免默认输出被模块日志淹没。备选「默认初始化 logger 到 error」会让同一条 spawn 错误以两种格式打印两次，且 `env_logger` 的时间戳/模块前缀在交互场景反而更难读，放弃。

### D2：`-v` 只控制 logger，映射为 info / debug

`Dev` 新增 `verbose: u8`（`-v` 可重复）。

- 计数 0 且未设 `RUST_LOG`：不初始化 logger（今天的行为）；
- 计数 1：`info`（start PID、start retry、退出原因）；
- 计数 ≥2：`debug`（追加 spawn 计划、状态机细节）。
- 设了 `RUST_LOG`：总是初始化 logger，`env_logger::Env` 让 `RUST_LOG` 过滤串优先于默认级别。

实现用 `Builder::from_env(Env::default().default_filter_or(level))`，**不**调用 `set_var`：`RUST_LOG` 一旦写入进程环境会被子进程继承，等于替用户程序打开调试日志（可能刷屏或泄露内部路径），必须避免。

初始化放在 `dev_cmd` 的提权拒绝之后、读取声明之前：拒绝路径不产生日志初始化副作用，声明解析期的校验错误也能进日志。

### D3：spawn 计划用 debug，且不含 env

`ManagedProgram::spawn` 在成功拉起前记一条 `debug!`：程序名、command、args、work_dir、user/group。env 不记——声明里的 env 可能包含 token。

### D4：与既有断言的兼容

既有测试只断言 `[名] fatal`、`[api] restarting (unhealthy)` 等子串；括号内的原因追加不破坏它们。`-v` 的日志走 stderr，与 `DevPrefixed` 的子进程前缀行共用 stderr，顺序可能交错，测试只做包含断言。

## Risks / Trade-offs

- **状态行变长**：spawn 错误文本可能很长（多层 context）。→ 只在失败转移行出现，且与 fatal 一起收敛；不截断以保证可诊断。
- **`-v` 日志与子进程输出交错**：单程序继承终端时两路写同一 fd。→ 日志是可选的诊断通道，顺序不构成契约。
- **依赖 fatal 的原因重复**：`fatal_reason` 已含 `dependencies unavailable: ...`。→ 仅在 `last_exit_error()` 存在且 fatal 原因不是依赖类时追加。
- **`RUST_LOG` 被用户设置**：可能非常啰嗦。→ 这是用户显式选择，`-v` 不覆盖它。

## Migration Plan

无迁移：默认输出仅追加括号原因，`-v` 为新增旗标。
