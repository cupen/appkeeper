## Why

声明文件目前无法引用「自己所在的位置」：`${CURDIR}` 这类占位符不在已知变量表里，会被原样保留，而 `command` 首 token 不经过 shell 直接按路径解析，于是 `command = "${CURDIR}/debug/sebas"` 在 `ak dev` / `ak compose up` 解析期就报 `cannot resolve command ... (no such executable)`。作者只能把绝对路径写死，或者同一份声明在不同机器 / 目录间手工改路径。`${CURDIR}` 更是 GNU Make 的惯用写法，从 Makefile 迁来的声明会直接踩坑。

## What Changes

- 声明文本替换新增三个内置变量，与 `-e/--env` 走同一条替换通道、作用于全部字段（`command`、`args`、`work_dir`、`env`、`desc` 等）：
  - `${CURDIR}`：声明文件所在目录（绝对路径，`ak dev -f` 指向别处时取文件所在目录，不取进程目录）；
  - `${PWD}`：运行 `ak` 时的进程工作目录（绝对路径）；
  - `${USER}`：调用者用户名（unix `USER` / `LOGNAME`，Windows `USERNAME`）——是**发起命令的人**，不是守护进程的服务账号，也不是程序 `user` 字段指定的运行身份。
- 内置值充当默认值：`-e CURDIR=...` 等显式传值可覆盖；`$${CURDIR}` 仍按既有 `$$` 规则转义为字面 `${CURDIR}` 交给程序 / shell。
- 未知变量（`${HOME}` 等）与运行期动作变量（`${program.<名>.<字段>}`）行为不变，继续原样保留。
- `ak dev` 与 `ak compose up` 共用同一套取值规则；`compose up` 的内置值在**客户端**计算后随既有 `vars` 字段送往守护进程，守护进程不自行推导（否则会把守护的 cwd / 服务账号误当成调用者）。
- 取值在渲染时冻结进快照：`${PWD}` / `${USER}` 随调用现场变化，同一 app 从不同目录 / 用户再 up 会判定为 `needs-update`；`${CURDIR}` 跟随声明文件位置，适合写进长期记录。
- 不在范围：`${HOME}` 等环境变量展开（保持「配置不随环境漂移」的现有设计），以及把运行期动作变量引入 `command` 字段。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `app-registry`：修改「声明式编排（compose up）」——`-e` 替换段落扩展为「`-e` + 三个声明内置变量」，补充取值、覆盖优先级、转义与快照冻结语义及场景。
- `foreground-run`：新增「dev 声明内置变量」——同一组内置变量在 `ak dev` 的取值规则，并声明与 `compose up` 同规则。

## Impact

- **后端**：`src/config.rs` 新增内置变量取值助手（`CURDIR` / `PWD` / `USER`），复用现有 `substitute_declaration_vars`，不新增配置字段。
- **CLI**：`src/main.rs` 的 `compose_up_cmd` 与 `dev_cmd` 在解析 `-e` 后合并内置值（`-e` 优先），再交给既有渲染 / 解析入口；`compose up` 协议不变（内置值复用现有 `vars`）。
- **文档**：`README.md` 开发模式与 `doc/compose-up.md` 占位符一节补充内置变量表与示例。
- **测试**：`config.rs` 单测（三变量在 `command` / `work_dir` / `env` 生效、`-e` 覆盖、`$$` 转义、未知变量不回归、`CURDIR` 与 `PWD` 取值来源不同）；`xtask e2e` 补一条 `ak dev` / `compose up` 使用 `${CURDIR}` 的声明。
- **兼容性**：既有声明不受影响；`${USER}` / `${PWD}` 之前作为未知变量透传给 shell，现在会在渲染期冻结——需要运行期取值的声明改用 `$${USER}` 转义，属行为收紧，在文档中注明。
