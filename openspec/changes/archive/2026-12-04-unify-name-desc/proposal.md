## Why

`app-id-name-desc` 给 app 引入了 id / 显示名 / desc 三段身份，而散装程序只有一个
「程序名」标识、没有说明的容身之处：`ak run --desc` 把说明写进一个为非 app 伪造的
`[app]` 表，并且进不了状态投影，`ak ps` 与 webui 都看不到。同一套系统里 app 与程序
各说一套词汇，`run --id` 给程序名安了一个「id」的名字，help 还称它为「app id」。
统一成「name（标识）+ desc（说明）」：一套词汇、两个字段，app 与程序共用。

## What Changes

- **BREAKING**：app 与程序统一为两个命名属性——`name`（标识：寻址、记录文件名、
  表键）与 `desc`（说明：仅展示）。不再有 `id`，也不再为 app 保留独立的显示名。
- **BREAKING**：`[app] id` 改为拒绝哨兵，错误说明应用名即注册记录文件名，可删除该键
  或改写为 `name`；`[app] name` 恢复为应用名，声明时须等于记录文件名。按显示名
  语义写下的 `[app] name = "商城前台"` 会被校验拒绝，并提示说明应写入 `desc`。
- **BREAKING**：CLI 三个动词统一——`compose`、`compose up`、`run` 一律 `--name` 为
  标识、`--desc` 为说明；`--id` 一律按未知参数拒绝（退出 2，提示 `--name`）。
- 新增程序级 `desc`（`[program.<name>] desc`），所有程序可声明。状态投影新增可空的
  `program_desc`，`description` 语义不变；程序说明的展示取 `program_desc`，未声明时
  回落到 `description`。
- `ak run --desc` 写入程序表，新生成的散装记录不再写 `[app]` 表；旧散装记录的
  `[app] desc` 不迁移，继续作为该程序的说明被读取。散装程序的说明由此首次进入
  状态投影（`app-registry` 已承诺该行为，实现一直没做到）。
- 投影移除 `app_name`；`ak ps` 的 APP 列只显示应用名；webui 的标签一律用 `name`，
  `desc` 保留在概况页与悬停提示中的呈现。
- `desc` 是纯展示信息：不进入程序定义哈希，改动不产生 pending、不重启，经巡检热生效。
- `run --force` 的逐字节比较契约不变：仅 `desc` 不同也算有差异。
- 非目标：缺省名 stem 推导对带点号命令的截断、顺延编号的复用、自动命名的持久标记。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `glossary`：「app id」与「显示名」两个术语替换为「应用名」与「desc」；标识符
  不变量覆盖程序级 `desc`。
- `configuration`：`[app]` 的身份字段改为 `name` + `desc`，`id` 为拒绝哨兵；新增
  程序级 `desc`；散装记录 `[app]` 表的定位；热更新例外改为「仅 `desc` 变化」；
  `config --init` 样例。
- `app-registry`：`compose` / `compose up` / `run` 的命名旗标统一为 `--name`；命名
  优先级、脚手架与链接形态的写入内容；散装记录 `--desc` 的落点；`compose up` 的
  旗标拒绝清单。
- `control-plane`：`/v1/run` 的命名参数；状态投影移除 `app_name`、新增可空的
  `program_desc`；`ak ps` 的 APP 列与描述列；compose up 端点族的校验措辞。
- `webui-api`：控制台端点与 WS 帧的程序投影同源规则（移除 `app_name`，
  `program_desc` 的增量推送）。
- `webui-ui`：侧栏、概况页、移除确认与总览的标签回到应用名；`desc` 的呈现位置。
- `apply-workflow`：「仅元数据变化不产生 pending」改为覆盖程序级 `desc`。
- `background-daemon`：隐式拉起协议场景中的命名旗标。

## Impact

- **CLI**（`src/main.rs`）：`compose` / `compose up` / `run` 的旗标定义、手写旗标扫描
  （`compose_up_form_end`、`compose_up_tweak_flags`、`split_adhoc_trailing`）与帮助
  文本；`--id` 的退出 2 拦截与迁移提示。
- **配置**（`src/config.rs`、`src/registry.rs`）：`AppMeta` 的 `id` 改为拒绝哨兵、
  `name` 改为标识；`ProgramRaw` / `ResolvedProgram` 新增 `desc`（不进 `def_hash`）；
  `validate_app_identity`；`app_id` 命名级联；`render_scaffold` 的散装形态与
  `apply_flags` 的写回键。
- **控制面与投影**（`src/server.rs`）：`ProgramInfo` 移除 `app_name`，新增可空的
  `program_desc`；`description` 语义不变。
- **守护循环**（`src/supervisor.rs`）：`detect()` 的热刷新覆盖程序级 `desc`；
  `resolve_standalone` 把旧 `[app] desc` 折叠为程序说明。
- **表格**（`src/shell.rs`）：APP 列回到应用名，描述列取 `description`。
- **webui**（`webui/src`）：`types.ts` 去掉 `app_name`，`app-label.ts` 的主次标签
  helper 收敛，各使用点回退。
- **线上契约**：`/v1/run` 的 `name` / `description` 与 compose up 端点的 `name`
  键名与语义不变；投影去掉 `app_name`、新增可空的 `program_desc`。
- **测试**：`cargo test`、webui 三连与 `xtask e2e` 中所有 `--id`、显示名、
  `app_name` 的断言随改。
- **文档**：README 的旗标表与迁移说明；AGENTS.md 中 `run` 一行过时的 `--app`
  表述；`conf/app.toml` 仍用昨天起已被拒绝的旧键 `description`，一并改为 `desc`。
- **兼容性**：破坏性硬切，不设别名。版本 0.1.0 未发布，沿用 `app-id-name-desc`
  的处理方式。
- **对在途变更的影响**：`add-foreground-run`（未实施）的工件按 `[app] id` 与显示名
  表述，须用 `openspec-update-change` 同步。本变更的 `configuration` 增量以当前主规范
  为底（`add-log-governance` 已归档，其合入只改「字段优先级」，与本变更无交集）；
  `add-process-sandbox` 仍在途且带同能力增量，后归档者复核「app 配置」requirement。
