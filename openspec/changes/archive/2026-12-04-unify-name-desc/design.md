## Context

动机见 proposal.md。以下是归档 `app-id-name-desc` 之后与本次直接相关的现状。

- **配置模型**：`AppMeta` 有 `id`（标识）、`name`（显示名）、`desc` 与拒绝哨兵
  `description`；`ResolvedApp.name` 即 id，另有 `display_name` / `desc`
  （`src/config.rs`）。程序表没有任何说明字段。
- **散装记录**：`--desc` 由 `render_scaffold(standalone = true)` 写进一个只含 `desc` 的
  `[app]` 表；`validate_app_identity` 对散装记录只放行 `desc`。
- **投影**：`ProgramInfo` 带 `app`、`app_name`、`name`、`description`。
  `program_info_state`（`src/server.rs`）按 `owner()` 在 `st.apps` 里找记录来取
  `app_name` / `description`——散装程序没有 owner，两者恒为空。规范里「散装记录的
  描述进 DESCRIPTION 列」的场景因此一直没被实现。
- **CLI**：`compose --id/--name/--desc`、`compose up --id`、`run --id/--desc`；除 clap
  外有三处手写旗标扫描（`compose_up_form_end`、`compose_up_tweak_flags`、
  `split_adhoc_trailing`）。命名级联在 `registry::app_id`；链接形态由 `apply_flags`
  写回 `id` / `name` / `desc`；可执行文件脚手架恒写 `id`。
- **比对与热刷新**：`def_hash` 序列化整个 `ResolvedProgram`，`app` 用
  `#[serde(skip)]` 排除；`detect()` 在发布 pending 的同一临界区就地刷新 `st.apps`
  的 `display_name` / `desc`。
- **webui**：`types.ts` 的 `app_name`，`lib/app-label.ts` 的四个标签 helper，被
  `console-tree`、`program-table`、`app-overview`、`dashboard` 使用。
- **线上契约**：`/v1/run` 的 `name` / `description` 与 compose up 端点的 `name`，键名
  本来就是目标模型的形状，本次不动。
- **约束**：所有配置结构都是 `deny_unknown_fields`，被移除的键要显式建模才能给出
  可操作的报错；WS 快照是具名 MessagePack；`ak ps` 的列宽已按显示宽度对齐。
- **在途改动**：工作区有未提交的 `src/config.rs`（`${NAME:-default}` 修复）与
  `src/supervisor.rs`（`kept_or_unloaded`），与本次要改的函数相邻；
  `add-process-sandbox` 带一份未归档的 `configuration` 增量（`add-log-governance` 已在
  本次规划期间归档，其合入只改「字段优先级」）。

## Goals / Non-Goals

**Goals:**

- 同一套词汇贯穿配置键、CLI 旗标、投影、表格与 webui，规范与实现一致。
- 被移除的每一种写法都有可操作的报错，没有静默忽略。
- `desc` 的任何改动都不产生 pending、不重启进程。

**Non-Goals:**

- 不为昨天的写法提供读时兼容（`[app] id`、显示名语义的 `[app] name` 直接拒绝）。
- 不改线上请求体与 compose up 的预览分类。
- 不做记录迁移工具，也不迁移旧散装记录。

## Decisions

### D1 被移除的键与旗标一律做成「拒绝哨兵」

- `AppMeta.id` 改为 `Option<toml::Value>` 的哨兵，与 `description` 同款：解析得到即
  报错，说明应用名即注册记录文件名，可删除该键或改写为 `name = "<记录文件名>"`。
  `name` 恢复为标识，沿用原 `id` 的校验（字符集、等于记录文件名）。
- CLI 的 `--id`：`compose` 与 `compose up` 由 clap 报未知参数（退出 2），三处手写扫描
  同步拒绝；`run` 沿用 `--app` 的先例——参数解析前拦截并给迁移提示。
- 按显示名语义写下的 `[app] name`（如 `"商城前台"`）会落进既有的「声明值 ≠ 记录
  文件名」分支，错误里追加一句「说明文字请写 `desc`」。
- 备选「`id` 作为 `name` 的只读别名」被否决：两个键并存等于没有统一，别名的出错面
  反而更大。备选「静默忽略 `id`」被否决：用户以为声明了标识，实际没有生效。

### D2 程序级 `desc` 挂在程序定义上，但不进定义哈希

- `ProgramRaw` 与 `ResolvedProgram` 各加 `desc: Option<String>`，后者标
  `#[serde(skip)]`——理由与 `app` 相同：改说明不改变进程行为，不该产生 pending。
- 约束与 `[app] desc` 是同一条（不超过 2048 字符、允许换行、无其他控制字符），校验
  函数抽成一处供两个层级共用。
- `desc` 不进 `AppDefaults`：`[app-default]` 的键表里没有它，`deny_unknown_fields`
  自然拒绝，不需要额外分支。
- 备选「说明留在记录级（`[app]`）」被否决：记录级元数据进不了散装程序的投影，而且
  要继续为非 app 写 `[app]` 表。

### D3 投影保留 `description`，新增可空的 `program_desc`

- `ProgramInfo` 去掉 `app_name`，新增 `program_desc`（程序自己声明的 `desc`，未声明
  为 `null`）；`description` 的键名与语义都不变，仍是所属记录的 `desc`。
- 展示规则只有一条：程序说明取 `program_desc`，未声明时取 `description`。`ak ps` 的
  描述列与 webui 的程序节点用它；app 节点与 App 概况继续只用 `description`。
- 散装程序：`resolve_standalone` 在解析期把旧 `[app] desc` 折叠进未自带 `desc` 的
  程序，投影不再需要为散装程序分支。同一行代码覆盖「程序级写法」「旧版 `[app]`
  写法」「app 内程序」三种来源。
- 备选「让 `description` 直接取合并后的文字（程序 desc，否则 app desc）」被否决：
  当 app 的第一个程序自带 `desc` 时，webui 的 App 概况和 app 节点的悬停提示会把程序
  说明当成 app 说明——现有键的语义被悄悄改掉，换来的只是省一个键。

### D4 热刷新沿用 `detect()` 的就地更新，扩到程序

- `detect()` 在发布 pending 的同一临界区里做两件事：刷新 `st.apps` 记录的 `desc`
  （`display_name` 字段删除）；对新解析出的每个程序，哈希未变而 `desc` 变了时就地
  写回运行定义的 `desc`。
- `desc` 不进哈希，这类变更本来就不产生 pending，比对逻辑不用动。
- WS 增量按 `ProgramInfo` 整体相等比对，`description` 或 `program_desc` 变化的条目
  自然进入下一次增量。

### D5 三个动词的命名入口收敛到同一条级联

- `registry::app_id` 改名为 `app_name`，规则不变：显式 `--name` > 声明的 `name` >
  目录名或可执行文件名；声明值与最终值不一致即报错并给出两种修复。
- 链接形态：显式 `--name` 且配置未声明 `name` 时写回 `name`，`--desc` 写回 `desc`
  （`apply_flags` 少写一个键）。可执行文件脚手架恒写 `name`，`--desc` 给出时写 `desc`。
- `run`：`render_scaffold(standalone = true)` 把 `--desc` 放进 `ProgramRaw.desc`，不再
  生成 `[app]`；守护进程暂存的解析结果同步。
- `compose up` 的 CLI 侧只读解析改读声明的 `name`。

### D6 表格与 webui 回到「名称即标识」

- `ak ps`：APP 单元格回到应用名；DESCRIPTION 取程序说明（D3 的回落规则）的首行，
  超过 60 个显示列截断；按显示宽度对齐的列宽逻辑保留。
- webui：删除 `app-label.ts` 的主次标签 helper，`types.ts` 去掉 `app_name`、加上
  `program_desc`；节点与单元格的标签直接取 `app` / `name`；悬停提示为
  「名称 — 说明」，app 节点取 `description`，程序节点取 D3 的回落值。
- 备选「保留 helper，让主标签恒等于应用名」被否决：留着会让人以为还有显示名。

### D7 `run --force` 不改逐字节比较

- 仅 `--desc` 不同也算有差异：重写记录、停旧启新，与现行契约一致；只改说明应直接
  编辑记录文件，经巡检热生效且不重启。
- 备选「仅元数据差异时只重写不重启」被否决：要给 `--force` 新增一种结果状态和对应
  的输出，而这条路径本就声明为「整文件重组并重启」。

## Risks / Trade-offs

- [一天内两次破坏性迁移（叠在昨天的硬切之上）] → 报错信息直接给出改写片段；README
  的 BREAKING 段落整理成一份迁移清单，分别给出「前天的写法」与「昨天的写法」该怎么改。
- [`[app] name` 的语义与昨天相反] → 按显示名语义写下的值会被「声明值 ≠ 记录文件名」
  拦下，并提示改写 `desc`；不会静默变成标识。
- [投影去掉 `app_name`] → 前端随二进制内嵌，不存在独立部署的旧前端；WS 快照是具名
  编码，旧客户端忽略新键即可。
- [旧散装记录的 `[app] desc` 被折叠进程序说明] → 只在解析期折叠，不改写文件；下一次
  `--force` 重写后自然变成程序级写法。
- [与在途的 `kept_or_unloaded` 改动同改 `detect()`] → 在独立 worktree 里实现，合入顺序
  由用户裁决（沿用昨天的做法）。
- [与 `add-process-sandbox` 同改 `configuration`] → 本变更的增量以当前主规范为底；
  后归档者复核「app 配置」与「校验规则」两个 requirement。
- [程序级 `desc` 让投影每行多一个键] → 上限沿用 2048 字符，且增量只在变化时下发。

## Migration Plan

- 升级前改写三类内容：
  - 配置里的 `[app] id = "x"`：删除，或改成 `name = "x"`；
  - 按显示名语义写的 `[app] name = "说明"`：改成 `desc = "说明"`；
  - 脚本里的 `--id` 改成 `--name`（`compose`、`compose up`、`run`），
    `compose --name "显示名"` 改成 `compose --desc "显示名"`。
- 升级后：`ak validate` 对未改写的记录逐条给出改写片段；旧散装记录不需要处理。
- 回滚：旧二进制会把标识语义的 `[app] name` 当成显示名，并因 `deny_unknown_fields`
  拒绝程序级 `desc`——回滚二进制时须同时回退配置。

## Open Questions

（无）
