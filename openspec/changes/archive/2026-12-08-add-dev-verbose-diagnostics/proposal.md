## Why

`ak dev` 启动失败时经常只剩两行状态提示，看不到原因。`work_dir` 不存在这类 spawn 失败根本起不了子进程，自然没有子进程输出；而 CLI 又没把 `ManagedProgram` 记录的错误打出来：`dispatch` 刻意不给 `dev` 初始化 logger，失败转移只打印 `[名] restarting` 与 `[名] fatal: start failed N 次 (budget M)`。实测 `work_dir = "${CURDIR}"`（被拼成不存在的 `<声明目录>/${CURDIR}`）时输出就只有这两行。

## What Changes

- **启动失败原因默认可见**（不需任何旗标）：`ak dev` 的失败转移行追加具体原因——spawn 失败打印 `[名] restarting (spawn error: No such file or directory (os error 2))`，子进程在 `startsecs` 内退出打印 `[名] restarting (exit code 1)` / `(signal 9)`；进入 fatal 时同样附带最后一次失败原因。
- **新增 `ak dev -v/--verbose`**（可重复）：`-v` 打开 appkeeper 自身的生命周期日志（info：启动 PID、重试、退出），`-vv` 打开 debug（含解析后的 command / args / work_dir 等 spawn 计划）；未加 `-v` 时行为不变（不初始化 logger）。设置了 `RUST_LOG` 时同样启用，且 `RUST_LOG` 的过滤串优先。
- `-v` 只影响日志级别，MUST NOT 把过滤串写进进程环境（否则子进程也会被点亮）；`ak dev` 仍然不写任何日志文件，保持零落盘的既有契约。
- 子进程的 stdout/stderr 转发行为不变：单程序继承终端、多程序逐行加 `[名] ` 前缀——这部分本来就可见，问题只在「进程没起来」的失败没有原因。
- 不在范围：`ak` 全局 `-v`、守护进程的 `log_level`、`ak run` / 守护形态的日志查看（后者已有 `ak log`）。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `foreground-run`：修改「dev 命令与声明发现」——专有旗标新增 `-v/--verbose`；新增「启动失败诊断与 verbose 日志」需求，规定失败原因默认可见、`-v` / `-vv` 的日志级别、`RUST_LOG` 优先级与零落盘约束。

## Impact

- **后端**：`src/main.rs` 的 `Dev` 参数增 `verbose` 计数并在 `dev_cmd` 初始化 `env_logger`；`src/foreground.rs` 的失败转移输出附带 `last_exit_error()` / `last_outcome()`；`src/program.rs` 补一条 spawn 计划的 `debug!`（command / args / work_dir / user）。
- **文档**：`README.md` 开发模式一节补 `-v/--verbose` 与「子进程输出本就转发、启动失败默认给原因」的说明。
- **测试**：`tests/foreground_dev.rs` 覆盖 spawn 失败原因、快速退出码、`-v` 生命周期日志与 `-vv` spawn 计划、`RUST_LOG` 独立生效、零日志落盘；既有 `[名] restarting` 断言保持兼容。
- **兼容性**：默认输出只增补括号内的原因，不改变退出码与状态语义；`-v` 是纯增量旗标。
