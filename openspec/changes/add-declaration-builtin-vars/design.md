# Design

## Context

声明文本的变量替换只有一个通道：`config::substitute_declaration_vars`（`src/config.rs`），在 `render_declaration_with_vars` / `resolve_declaration_for_run` 解析 TOML 之前执行。两个入口的调用方不同：

- `ak dev`：CLI 进程内直接调用 `resolve_declaration_for_run`，`base_dir` 由 CLI 计算（`compose_up_base_dir`，已 `canonicalize`）。
- `ak compose up`：CLI 只读取声明文本、`base_dir`、`-e` 变量与 `caller_path`，经 `/v1/compose/up/preview` 与 `/v1/compose/up` 送到守护进程；**渲染发生在守护进程侧的 HTTP 线程**（`src/server.rs` 的 `respond_compose_preview` / `compose_up`，`src/supervisor.rs` 的 `cmd_compose_up`），两半共用请求里的 `vars`。

这条路径决定了取值端：守护进程的工作目录与服务账号都不属于「调用者」，在守护侧推导 `PWD` / `USER` 会取错值。

## Goals / Non-Goals

**Goals:**

- 三个内置变量在两条声明入口（`ak dev`、`ak compose up` 的预览与提交）取值一致。
- 不新增配置字段、不改控制面协议，`vars` 仍是唯一的声明变量传递通道。
- `-e` 覆盖、`$$` 转义、未知变量透传等既有规则原样保留。

**Non-Goals:**

- 不把 `${HOME}` 等环境变量纳入内置展开（配置不随环境漂移的既有设计）。
- 不让运行期动作变量（`${program.<名>.<字段>}`）进入 `command` / `work_dir`；它们的替换层仍在动作执行时。
- 不为 `ak compose <目录|文件>` 的既有注册 / 脚手架路径新增变量语义（该路径本身不做声明渲染）。

## Decisions

### D1：内置值在 CLI 侧计算，随既有 `vars` 传给守护进程

新增 `config::declaration_builtin_vars(base_dir: &Path) -> BTreeMap<String, String>`，在 `compose_up_cmd` 与 `dev_cmd` 中先取内置值、再合并 `-e`（同名后者覆盖），随后沿用既有调用链：

- `ak dev` → `resolve_declaration_for_run(..., &vars, ...)`；
- `ak compose up` → 既有请求体的 `vars` 字段。

理由：`compose up` 的渲染在守护进程内执行，而 `PWD` / `USER` 的语义主体是发起命令的进程；放在 CLI 侧计算既得到正确值，又不需要扩展请求协议（`vars` 已经是「本次调用的变量集」）。守护进程不需要知道内置变量的存在，`substitute_declaration_vars` 保持纯名字替换。

备选：给请求体增加 `caller_pwd` / `caller_user` 字段，由守护进程合并——多改一处协议与序列化，收益为零；或在守护侧读 `std::env::current_dir()` / 服务账号——语义错误，直接排除。

### D2：三个变量的取值来源

- `CURDIR`：`base_dir` 的绝对路径。`base_dir` 已是声明文件所在目录的 `canonicalize` 结果（`-f` 时取文件所在目录，`dir` 时取该目录），与相对 `work_dir` 的基准完全一致，经 `display_absolute` 处理 Windows 的 `\\?\` 前缀。
- `PWD`：`std::env::current_dir()` 的绝对路径；取不到（如工作目录已被删除）时不注入该名字，按「未传值」规则原样保留。
- `USER`：unix 读 `USER`，回落 `LOGNAME`；Windows 读 `USERNAME`；非空才注入，取不到时同样不注入。

两者「取不到就不注入」而不是填空串：空串会让 `command = "${PWD}/bin/x"` 变成 `/bin/x`，比保留字面量更危险；保留字面量会在命令解析阶段显式报错，可诊断。

### D3：`USER` 是调用者，不是运行身份

文本替换在渲染期只发生一次，而 `[program.*] user` 是按程序解析的运行身份（同一份声明里各程序可以不同），文本级替换无法也不应在此时知道它。因此 `${USER}` 定义为发起 `ak` 的用户名，与守护进程服务账号、程序 `user` 字段无关；需要运行身份的程序应直接读自己的环境变量（进程继承的环境即运行身份的环境）。

备选：按程序在 spawn 时替换——只对 `command` 可行，对 `work_dir` / `env` 等字段不可行，且同一段文本会因程序而异，放弃。

### D4：合并顺序与转义

内置值先入 map，`-e` 后 `extend`，即显式传值优先。`-e CURDIR=/x` 是合法用法（CI 固定路径），不设为保留名。既有 `$$` 规则不动：`$${USER}` 在文本替换后成为字面 `${USER}`，交给程序 / shell。

### D5：取值随渲染冻结，跨调用比对如实反映

`compose up` 落盘的是替换后的快照，因此 `PWD` / `USER` 变化会表现为 `needs-update`。这与 `-e` 的既有语义一致（值变了再 up 就是一次有差异更新），不需要特殊处理；文档建议长期记录用 `${CURDIR}`。

## Risks / Trade-offs

- **行为收紧**：`${USER}` / `${PWD}` 以前作为未知变量原样透传，动作命令里由 shell 在运行期展开；现在会在渲染期冻结。→ 文档注明，需要运行期取值用 `$${USER}` / `$${PWD}` 转义。
- **守护进程收到旧客户端的 `vars`**：不含内置值，`${CURDIR}` 等按未知变量保留，退化为今天的行为，不产生错误语义。→ 同版本客户端内无此问题，无需兼容层。
- **`PWD` / `USER` 不可得**（删除了 cwd 的进程、极简服务环境）：变量不注入，若用在命令路径上会在解析期报「找不到可执行文件」。→ 报错可定位；`CURDIR` 不受影响。
- **快照漂移**：从不同目录 / 用户重复 up 会重写记录。→ 属预期；`${CURDIR}` 是稳定选择。

## Migration Plan

无数据迁移：纯增量变量名，既有声明不受影响。发布后更新 README 与 `doc/compose-up.md` 的占位符说明即可。
