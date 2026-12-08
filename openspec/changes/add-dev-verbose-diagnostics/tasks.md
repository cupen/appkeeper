# Tasks

## 1. 失败原因默认可见

- [x] 1.1 在 `src/foreground.rs` 的 `emit_transition` 中为 `Backoff` 与 `Fatal` 追加失败原因：优先 `last_exit_error()`（spawn 失败），否则 `last_outcome()` 的 exit code / signal；依赖不可用的 fatal 不重复追加。验证：`tests/foreground_dev.rs` 新增用例——`work_dir` 不存在的声明输出含 `restarting (spawn error:` 且 fatal 行带同一原因、退出码 1；`sh -c 'exit 3'` 在 `startsecs` 内退出的输出含 `exit code 3`。运行 `cargo test --test foreground_dev`。

## 2. `-v/--verbose` 与 spawn 计划

- [x] 2.1 在 `src/main.rs` 的 `Dev` 参数新增可重复 `-v/--verbose`（`ArgAction::Count`），在 `dev_cmd` 提权拒绝之后按计数初始化 `env_logger`（0 且无 `RUST_LOG` 不初始化；1 → `info`；≥2 → `debug`；`RUST_LOG` 优先且永不 `set_var`）。验证：`tests/foreground_dev.rs` 断言 `-v` 的 stderr 含 `starting (pid`、`-vv` 含 debug 级 spawn 计划；`RUST_LOG=debug` 不带 `-v` 也输出内部日志；声明目录零新增文件、子进程环境无 `-v` 注入的 `RUST_LOG`。运行 `cargo test --test foreground_dev`。
- [x] 2.2 在 `src/program.rs` 的 spawn 成功路径前补一条 `debug!`：程序名、command、args、work_dir、user/group（MUST NOT 记录 env）。验证：上述 `-vv` 用例断言该行包含声明里的 work_dir 且不包含 env 值。

## 3. 文档

- [x] 3.1 在 `README.md` 开发模式一节补充：子进程 stdout/stderr 本就转发（单程序继承、多程序加前缀）；启动失败默认带原因；`-v` / `-vv` 打开内部日志且 `RUST_LOG` 优先；`-v` 不落盘、不影响子进程。验证：文档示例在临时目录实际执行 `ak dev` / `ak dev -v`，输出与描述一致。

## 4. 集成验证

- [ ] 4.1 运行 `cargo test --workspace` 与 `cargo run -p xtask -- e2e`，确认既有 `restarting` / `fatal` 断言、退出码与零落盘场景无回归；`openspec validate add-dev-verbose-diagnostics --strict` 通过（仅既有长需求块 warning 可接受）。

## Workflow follow-up

- 评审通过后归档该 change（`openspec archive add-dev-verbose-diagnostics --yes`），并用 `openspec validate --specs` 确认正式规范无损合入。
