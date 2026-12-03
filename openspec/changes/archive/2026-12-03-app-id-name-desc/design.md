## Context

- app 的身份今天是位置化的：`app_dir/<name>.toml` 的文件名即标识，配置内不写。`registry::list`
  按文件名列出、顶层即 app / `adhoc/` 即散装、坏文件隔离，都建立在这一事实上。
- `[app]` 表即 `AppMeta`（`deny_unknown_fields`）：`description` 加应用级默认值。链路为
  `ResolvedApp.description` → 运行态 `AppRecord.description` → 投影 `ProgramInfo.description` →
  `ak ps` 的 DESCRIPTION 列；webui 的 TS 镜像里没有这个字段。
- 元数据不在程序定义哈希内（`def_hash` 序列化 `ResolvedProgram`，`app` 被 skip）：改
  `description` 不产生 pending。但 `detect()` 只发布 `pending` 与文件戳，`st.apps` 仅在
  `apply_detection` 里整体替换。
- CLI 的 `--name`（`compose` / `compose up` / `run`）一律指标识。`main.rs` 除 clap 外还有手写
  旗标扫描（`compose_up_form_end`、`compose_up_tweak_flags`、compose 旗标解析）与
  `compose_up_app_name`（compose up 的默认名）。
- WS 快照用 `rmp_serde::to_vec_named`（具名编码，新增字段向后兼容）；增量按 `ProgramInfo`
  整体相等比对。
- 表格列宽按 `chars().count()` 计算；仓库没有显示宽度依赖。
- 工作区有一份与本变更无关的在途改动：`src/supervisor.rs` 的 `detect()`（`kept_or_unloaded`），
  与本变更要改的是同一个函数。

## Goals / Non-Goals

**Goals:**

- 配置、CLI、投影、表格、webui 对 `id` / `name` / `desc` 用同一套词汇、同一条规则。
- 显示名与描述是纯展示信息：不触发 pending、apply 或重启，三处投影同源。
- 既有线上契约不变：HTTP 请求字段、投影既有键、`<app>/<program>` 寻址文法。

**Non-Goals:**

- 不给程序或自定义动作加显示名 / 描述。
- 显示名不参与寻址、排序或任何唯一性判定。
- 不重命名内部以 `name` 指代 id 的字段（`ResolvedApp.name`、`AppRecord.name`、投影键 `app`）。
- 不提供过渡守卫或弃用别名：`--name` 的语义直接切换，`description` 直接拒绝。

## Decisions

### D1 数据模型：三个新键，`description` 留作拒绝哨兵

- `AppMeta` 新增 `id` / `name` / `desc`，`description` 改为拒绝哨兵字段，沿用 `log_max_size`
  的先例：解析得到即报错，错误里给出 `desc = "…"` 改写片段。
- `ResolvedApp.name` 仍是 id；新增 `display_name: Option<String>`；`description` 改名 `desc`。
  下游 `registry::ListedApp`、`supervisor::AppRecord` 与暂存 app 同步携带。
- 备选「内部字段全改为 `id`」被否决：`name` = id 贯穿寻址、日志、投影与九千行的 supervisor，
  全量改名风险高而对行为无收益，还会与在途的 supervisor 改动正面冲突。改为在字段文档注释
  写明「`name` 即 app id」。

### D2 `id` 一致性在解析层校验，注册路径因此天然零副作用

- `resolve_record` 比较 `[app] id` 与传入的记录名，不一致即报错并指明两者与两种修复方式
  （改 `id` 或改记录文件名）。`validate` 与检测期隔离共用这一处；compose 与 compose up 在
  落盘前都要经过解析，不必各自再实现一遍。
- 命名解析处（`registry::add_config` / `add_scaffold`、`main.rs` 的 `compose_up_app_name`）
  只负责算出最终 id，并把「声明值 ≠ 最终值」翻译成可操作的错误。
- 备选「只在注册时校验」被否决：手工改名记录文件会绕过校验，而记录文件名正是身份来源。

### D3 命名优先级：`--id` > 声明的 `id` > 目录名 / 可执行文件名

- 一个纯函数 `app_id(explicit, declared, fallback)` 供 compose 的两种形态与 compose up 共用。
- compose up 的默认名仍在 CLI 侧算（`compose_up_app_name`）：对声明文本做一次只读解析取
  `[app] id`，解析失败按未声明处理（守护进程随后会报出真正的解析错误）。请求体的 `name`
  仍携带最终 id；守护进程在 `render_declaration_with_vars` 里再校验一次声明 id 与请求名
  一致，故不一致在预览阶段即被拒绝。
- 备选「由守护进程推导默认名」被否决：要改请求体语义（`name` 可缺省），换来的只是省掉
  CLI 侧的一次只读解析。

### D4 旗标：clap 定义与手写扫描同步

- `compose`：`--id`（标识）、`--name`（显示名）、`--desc`。`compose up`：只把 `--name` 改为
  `--id`，不设显示名 / 描述旗标——二者是声明内容，随 `.appkeeper.toml` 生效，沿用「仅五类
  旗标、内容微调旗标被拒」的既有规则；若允许旗标，带旗标注册出的记录会与声明漂移，下一次
  不带旗标的 `up` 即被判为 needs-update。`run`：`--id`、`--desc`；`--name` 不再定义，由
  clap 报未知参数（退出码 2），与 `--app` 的先例一致。
- `main.rs` 的三处手写扫描与帮助文本同步。`client.rs` 只把新旗标映射到既有请求字段
  （`name`、`description`），线上契约不动（D10）。

### D5 旗标落点

- 链接形态：`--name` / `--desc` 写入部署文件的 `[app]` 表，与其他微调旗标同一落点
  （`apply_flags`）；显式给出 `--id` 而配置未声明 `id` 时一并写入 `id`，未给则不写。
- 可执行文件脚手架：恒写 `id = <app id>`。
- run：仅 `--desc` 给出时写只含 `desc` 的 `[app]` 表（与现状一致）；其中出现 `id` / `name`
  由解析层拒绝（D2 同处）。

### D6 投影：`ProgramInfo` 增量加 `app_name`

- `app_name: Option<String>`（serde default）：app 内程序取所属 app 的 `display_name`，未声明
  与散装程序为 `null`。`description` 键名不动，取值改为 `desc`。
- 一个结构体同时服务 `/v1/status`、`/v1/programs`、`/api/*` 与 WS，三处自然同源；WS 快照是
  具名 MessagePack，旧前端忽略新键即可。
- 备选「`StatusDoc` 增顶层 `apps[]`」被否决：webui 需要另做 join，增量帧要新增一条变更
  通道，改动面大而无对应收益。

### D7 元数据热生效：`detect()` 就地刷新两个元数据字段

- `detect()` 在发布 `pending` 的同一临界区里，对 `st.apps` 中仍存在的 app 就地刷新
  `display_name` / `desc`；`priority`、集合成员与程序定义仍只经 apply 变更。解析失败的记录
  （kept old config）不刷新。
- WS 增量按 `ProgramInfo` 相等比对，元数据刷新后该 app 的全部程序行自然进入下一次增量，
  不需要新的事件类型。
- 备选「维持只在 apply 时刷新」被否决：显示名成为 webui 主标签后，改了名字要靠一次报
  「no changes」的 apply 才可见，无法向用户解释。

### D8 表格：APP 列主显显示名，按显示宽度对齐

- APP 单元格：有显示名时为 `显示名 (id)`，否则仅 `id`（与今天逐字节一致）。描述单元格取
  `desc` 首行，超过 60 个显示列截断并加 `…`。
- 列宽改用 `UnicodeWidthStr::width`（新增 `unicode-width` 依赖）。`ps --all` 的离线清单同
  规则；shell 的 `ps` 共享渲染器，自动跟随。

### D9 webui：一个 helper 决定主次标签

- `appLabel(p) = p.app_name ?? p.app`、`appSecondary(p) = p.app_name ? p.app : null`。侧栏树、
  总览分组标题、程序表 APP 单元格、App 概况标题区与移除确认文案统一取用；路由、选中态与
  全部操作仍用 `p.app`。
- App 概况页在标题下方完整渲染 `desc`（保留换行），其余位置放进 `title`。

### D10 线上契约不动

- `/v1/run` 的 `name` / `description`、compose up 端点的 `name`、投影的 `app` / `description`
  键名与语义保持不变。改名只发生在 CLI 旗标与配置键。

## Risks / Trade-offs

- [`--name` 语义静默翻转，旧脚本 `compose --name x` 变成设置显示名] → 无守卫是明确决策；
  帮助文本把 `--id`「标识」与 `--name`「显示名」写清，README 以 BREAKING 标注并给迁移示例。
- [旧键 `description` 硬切，既有配置（含 `run --description` 的产物）升级后非法] → 错误信息
  直接给出 `desc = "…"` 改写片段；README 给迁移说明。
- [与在途的 `supervisor.rs` 改动同改 `detect()`] → 在独立 worktree 里实现，避免与未提交改动
  互相污染；合入顺序由用户裁决。
- [与 `add-log-governance` 同改「app 配置」requirement] → 本变更的增量已以其净改动为底；
  后归档者在归档前复核该 requirement。
- [中英文混排的表格对齐] → `unicode-width`，并用含中文显示名与描述的单测钉住列边界。
- [`desc` 逐程序行携带带来的投影体积] → 上限 2048 字符，且增量只在变化时下发。
- [目录名 ≠ 声明 id 的既有部署，升级后默认注册名改变] → 只对声明了 `id` 的配置生效，
  未声明者行为不变。

## Migration Plan

- 升级前：把配置里的 `[app] description` 改写为 `desc`；脚本里 `compose --name X` /
  `compose up --name X` 改为 `--id X`，`run --name X` 改为 `--id X`，`--description` 改为
  `--desc`。
- 回滚：旧版二进制会因 `deny_unknown_fields` 拒绝 `id` / `name` / `desc`，回滚二进制时须同时
  回退配置（删 `id`、`name`，`desc` 改回 `description`）。
