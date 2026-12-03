## Why

app 的身份今天只有一个概念——「app 名」，即 `app_dir` 里注册记录的文件名，配置文件内不写；
面向人的描述只有一个可选的 `description`，且 webui 完全不消费它：侧栏树、仪表盘分组标题、
应用概况页标题、程序表格的 APP 单元格全是裸 id。给机器寻址用的名字和给人看的名字被混为
一个，既没法给 app 起一个可读的名字，也让 CLI 旗标（`--name` 实指标识）与配置词汇割裂。
本变更把 app 的身份收敛为 `id` / `name` / `desc` 三段：`id` 给机器寻址，`name` 给人看，
`desc` 承载较长的描述。

## What Changes

- **配置三段（BREAKING）**：`[app]` 表新增 `id`（可选；写了必须等于注册记录文件名，否则
  校验拒绝）与 `name`（显示名：可选、任意 Unicode、不要求跨 app 唯一）；`description`
  改名为 `desc`，旧键在解析期被拒绝并直接给出改写片段。
- **CLI 旗标直接切换（BREAKING，无过渡守卫）**：`compose` 与 `compose up` 的 `--name`
  （原义：标识）改为 `--id`；`compose` 的 `--name` 变为显示名、`--description` 改为
  `--desc`；`compose up` 不设显示名 / 描述旗标（二者随声明文件生效，沿用「仅五类旗标、
  声明文件是唯一内容事实源」的既有规则）；`run` 的 `--name` 改为 `--id`，`--description`
  改为 `--desc`。旧脚本里的 `compose --name x` 从此表示「显示名为 x」，标识回落到默认名。
- **注册命名以声明为准**：未给 `--id` 时默认名 = 配置声明的 `[app] id`（无声明则沿用目录名 /
  可执行文件名）；`--id` 与声明的 id 不一致时在注册前报错、零副作用。可执行文件脚手架恒写
  `id`。
- **散装程序保留描述并改名**：`run --desc` 写 metadata-only 的 `desc`；散装记录不是 app，
  其 metadata 表出现 `id` / `name` 被拒。
- **投影与显示**：状态投影逐程序行新增所属 app 的显示名（`/v1/status`、`/api`、WS 快照与
  增量帧三处同源）；`ak ps` 系列（含 `--all`、离线清单、shell `ps`）的 APP 列主显
  `显示名 (id)`，未写 name 时输出与原先逐字节一致；webui 四处 app 标签改为显示名为主、
  id 弱化并列，`desc` 显示在应用概况页头部。
- **元数据热生效**：只改 `name` / `desc` 的配置不产生 pending、不需要 apply、不重启任何
  进程，下一个巡检周期即在三处投影可见。
- **术语**：用户可见文案（CLI 帮助、错误信息、README）与规范正文中的「app 名 / app name」
  统一改称 **app id**。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `glossary`: 新增 app id / 显示名 / desc 的术语定义；标识符不变量把「app 名」改称 app id，
  并明确显示名不是标识符、不参与寻址。
- `configuration`: `[app]` 表的三段字段及其校验（id 与记录文件名一致、name / desc 约束、
  旧键 `description` 拒绝并给改写、散装记录只认 `desc`）；仅元数据变化的文件热生效；
  `config --init` 样例模板；相关场景的旗标改名。
- `app-registry`: `compose` / `compose up` / `run` 的旗标改名与注册命名规则（声明即默认名、
  `--id` 只能确认、不一致零副作用拒绝）；脚手架与旗标回写落 `id` / `name` / `desc`；散装
  记录的 metadata 表只认 `desc`。
- `control-plane`: 状态投影的逐程序行新增 `app_name`；新增「`ps` 表格的 app 标签呈现」
  要求（覆盖 `ak ps`、`--all`、离线清单与 shell `ps`）；CLI 控制命令与注册端点中的旗标
  改名。
- `background-daemon`: 隐式拉起场景中的旗标改名。
- `webui-ui`: 左侧导航、应用概况、全局总览与移除确认中的 app 标签改为显示名为主。
- `webui-api`: 投影镜像新增 `app_name`；仅元数据变化经 STATUS 增量帧下发。
- `apply-workflow`: 仅元数据变化的文件不产生 pending，运行态元数据随巡检刷新。

## Impact

- **配置解析**：`src/config.rs`（`AppMeta` 的 `id` / `name` / `desc` 与 `description` 拒绝
  哨兵、`resolve_record` 的 id 一致性与元数据校验、`APP_EXAMPLE_SAMPLE`、`compose up` 声明
  渲染的默认名）。
- **注册表与 CLI**：`src/registry.rs`（`AddOptions`、命名优先级、`apply_flags`、脚手架、
  `ListedApp`）、`src/main.rs`（旗标定义与帮助文本）、`src/shell.rs`（表格 APP 列、按显示
  宽度对齐、描述单元格截断）、`src/client.rs`（run / compose up 的旗标到请求字段映射）。
- **守护进程与控制面**：`src/supervisor.rs`（`AppRecord` 元数据、`detect` 刷新运行态元数据）、
  `src/server.rs`（`ProgramInfo.app_name`）。
- **webui**：`lib/types.ts`、`lib/store.ts`、`components/console-tree.ts`、`views/dashboard.ts`、
  `views/app-overview.ts`、`components/program-table.ts` 及其测试。
- **测试与文档**：`xtask` e2e 中大量 `--name` / `--description` 用例需改名并补新场景；
  README 的旗标说明与示例。
- **兼容性**：带 `description` 键的既有配置升级后即非法（validate 失败、检测期 kept old
  config），需改写为 `desc`；`compose` 的 `--name` 语义翻转、`compose up` 与 `run` 的
  `--name` 不再被接受，均为硬切。
- **规范依赖**：与在途 change `add-log-governance` 同改 `configuration` 的「app 配置」
  requirement；本变更的增量以「主规范 + 该 change 的增量」为底，归档顺序不限，但后归档者
  须在归档前复核该 requirement。
- **不动的线上契约**：HTTP 请求体字段名（`/v1/run` 的 `name`、compose up 端点的应用名
  字段）与投影既有键（`app`、`description`）保持不变；改名只发生在 CLI 旗标与配置键。
