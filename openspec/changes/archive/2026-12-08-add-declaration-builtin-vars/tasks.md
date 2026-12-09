# Tasks

## 1. 内置变量取值与 CLI 接入

- [x] 1.1 在 `src/config.rs` 新增 `declaration_builtin_vars(base_dir: &Path) -> BTreeMap<String, String>`：`CURDIR` 取 `display_absolute(base_dir)`，`PWD` 取 `std::env::current_dir()`，`USER` 按平台读 `USER` / `LOGNAME` / `USERNAME`；后两者取不到时不注入。验证：`cargo test -p appkeeper config` 中新增单测覆盖三值、Windows 前缀剥离（cfg 编译）与「不可得则不注入」。
- [x] 1.2 在 `src/main.rs` 的 `dev_cmd` 中先取内置值再合并 `-e`（`-e` 覆盖），随后传入 `resolve_declaration_for_run`；在 `tests/foreground_dev.rs` 新增用例：声明目录内放可执行脚本，`command = "${CURDIR}/<脚本>"`、`work_dir = "${PWD}"`，从另一工作目录以 `-f` 运行并断言程序启动与 cwd，同时断言 `$${USER}` 保持字面量。验证：`cargo test --test foreground_dev`。
- [x] 1.3 在 `src/main.rs` 的 `compose_up_cmd` 中同样合并内置值后写入既有请求 `vars`（预览与提交共用），不扩展协议；扩展 `xtask/src/e2e.rs` 的 compose up 变量场景（CU1b 一带）：声明用 `${CURDIR}`（`work_dir` / `env`）/ `${PWD}` / `${USER}` / `$${USER}`，断言注册记录中前三者已替换为预期绝对值、转义项保留字面量，并验证 `-e CURDIR=...` 覆盖。验证：`cargo run -p xtask -- e2e`。

## 2. 文档

- [x] 2.1 在 `doc/compose-up.md`「占位符」一节新增内置变量表（`CURDIR` / `PWD` / `USER` 的定义、`-e` 覆盖、`$$` 转义、快照冻结与 `$${USER}` 运行期取值的建议），并更新 `README.md` 开发模式与 compose up 段落引用；验证：示例在临时目录按文档命令实际执行（`ak dev` / `ak compose up -e`）与记录内容一致，且与 1.3 的 e2e 断言不矛盾。

## 3. 集成验证

- [x] 3.1 运行 `cargo test --workspace` 与 `cargo run -p xtask -- e2e`（含浏览器段），确认既有 `-e` / 未知变量透传 / 动作变量场景无回归；`openspec validate add-declaration-builtin-vars` 通过（仅既有长需求块 warning 可接受）。

## Workflow follow-up

- 评审通过后归档该 change（`openspec archive add-declaration-builtin-vars --yes`），并用 `openspec validate --specs` 确认正式规范无损合入。
