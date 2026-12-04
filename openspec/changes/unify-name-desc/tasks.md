## 1. 配置模型

- [x] 1.1 `AppMeta`：`id` 改为拒绝哨兵（报错说明应用名即注册记录文件名，可删除或改写为 `name = "<记录文件名>"`），`name` 恢复为标识并沿用原 `id` 的校验（字符集、等于记录文件名），删除显示名校验；按显示名语义写下的 `name` 在「声明值 ≠ 记录文件名」的错误里提示改写 `desc`；验证：单测覆盖旧键 `id` 的改写片段、name 与记录文件名一致/不一致、显示名式写法的提示
- [x] 1.2 `ProgramRaw` / `ResolvedProgram` 新增 `desc`（后者 `#[serde(skip)]`），`[app] desc` 与程序级 `desc` 共用一条校验（长度、换行、控制字符），`[app-default]` 写 `desc` 被拒；验证：单测覆盖程序级 desc 合法与超长、`app-default` 拒绝、仅改 desc 时 `def_hash` 不变
- [x] 1.3 `resolve_standalone`：把旧记录 `[app]` 表里的 `desc` 折叠进未自带 `desc` 的程序；散装记录的 `[app]` 表出现 `name` 仍被拒绝；验证：单测覆盖旧写法（`[app] desc`）与新写法（程序表 `desc`）解析出的程序说明一致
- [x] 1.4 `ak config --init` 的 `example.toml.sample` 改为 `name` / `desc` 两段样例加一个带 `desc` 的程序样例，不含 `description` 与 `id`；验证：init 单测断言样例内容
- [x] 1.5 `ak validate` 对含 `[app] id` 或显示名式 `name` 的记录逐条报错并给出改写片段；验证：对临时目录中的三类旧记录跑 `validate`，断言退出码与错误文本

## 2. CLI 与注册

- [x] 2.1 `compose`：`--name` 为应用名、`--desc` 为说明，`--id` 按未知参数退出 2 并提示 `--name`，帮助文本同步；验证：单测断言 `ak compose --id x` 退出 2、`ak compose --help` 不含 `--id` 与「显示名」
- [x] 2.2 `compose up`：`--name` 为应用名，`--desc` 在 `up` 前后均以用法错误拒绝，`--id` 拒绝；`compose_up_form_end`、`compose_up_tweak_flags` 与 `declared_id`（改名并改读 `name`）同步；验证：单测覆盖三种旗标的接受与拒绝、缺省名取声明的 `name`
- [x] 2.3 `run`：`--name` 为程序名、`--desc` 写入程序表，`split_adhoc_trailing` 的旗标表同步，`--id` 在参数解析前拦截并给迁移提示，帮助文本改称「程序名」；验证：单测断言 `--id` 退出 2、`-- cmd --name x --desc y` 拆分正确、帮助文本不含「app id」
- [x] 2.4 `registry::app_id` 改名为 `app_name` 并更新全部调用点与错误文本（「声明的 name 与最终应用名不一致」及两种修复），`AddOptions` 去掉显示名字段；验证：命名级联单测通过
- [x] 2.5 写回与脚手架：链接形态在显式 `--name` 且配置未声明时写回 `name`、`--desc` 写回 `desc`；可执行文件脚手架恒写 `name`；`run` 的脚手架把 `--desc` 放进 `[program.<name>]` 且不生成 `[app]`；验证：单测断言三种产物文本
- [x] 2.6 `run --force` 保持逐字节比较：仅 `--desc` 不同也重写并停旧启新；验证：supervisor 单测断言 desc-only 差异走重启路径

## 3. 守护进程与投影

- [x] 3.1 `/v1/run` 请求体键名不变（`name` / `description`），守护进程把 `description` 落为暂存程序的 `desc`；验证：supervisor 单测断言暂存记录与落盘记录的程序 desc
- [x] 3.2 `ProgramInfo`：移除 `app_name`，新增可空 `program_desc`，`description` 语义不变；散装程序的说明经 `program_desc` 进入 `/v1/status`、`/v1/programs` 与 `/api/*`；验证：server 单测覆盖 app 内程序（自带与未自带 desc）与新旧两种散装记录
- [x] 3.3 `detect()` 热刷新：在同一临界区刷新记录的 `desc`，并对哈希未变而 `desc` 变化的程序就地写回，不产生 pending；验证：supervisor 单测断言仅改 `[app] desc` 或程序 `desc` 后 pending 为空、pid 不变、投影为新值
- [x] 3.4 WS 快照与增量帧携带 `program_desc`，仅 desc 变化时相关程序条目进入增量且无 pending 事件；验证：web 单测断言帧字段与增量内容
- [x] 3.5 compose up 端点族的校验文本改为「声明的 `[app] name` 与请求的应用名不一致」；验证：server 单测断言错误文本

## 4. 表格与 webui

- [x] 4.1 `ak ps`、shell 的 `ps` 与离线清单：APP 单元格只显示应用名，DESCRIPTION 取 `program_desc`（未声明时取 `description`）的首行并按 60 显示列截断，列宽仍按显示宽度对齐；验证：shell 单测覆盖中文说明的列边界与回落规则
- [x] 4.2 webui：`types.ts` 去掉 `app_name`、加上 `program_desc`，删除 `app-label.ts` 的主次标签 helper，侧栏节点、程序表、总览与详情页的标签直接取应用名与程序名，悬停提示附带说明（app 取 `description`，程序取回落值），进程详情页显示程序说明；验证：`pnpm exec tsc --noEmit && pnpm test && pnpm build`
- [x] 4.3 重新 `cargo build` 以嵌入新前端；验证：构建通过且产物包含新 bundle

## 5. 测试、文档与收尾

- [x] 5.1 `cargo test --workspace`：把所有 `--id`、显示名与 `app_name` 的断言改为新口径，全绿；验证：命令退出 0
- [x] 5.2 `xtask e2e`：`--id` 场景改为 `--name`，新增三个动词对 `--id` 退出 2、`run --desc` 落进程序表且 `ak ps` 的 DESCRIPTION 列可见、脚手架恒写 `name`、旧键 `[app] id` 被 `validate` 拒绝、投影含 `program_desc` 且不含 `app_name`、浏览器段标签为应用名；验证：`cargo run -p xtask -- e2e`
- [x] 5.3 文档：README 的旗标表、`[app]` 示例与 BREAKING 迁移清单（前天与昨天两种写法各怎么改），AGENTS.md 中 `run` 一行的 `--app` 改为 `--name`，`conf/app.toml` 的旧键 `description` 改为 `desc`；验证：文档里的命令可直接复制执行
- [x] 5.4 兼容性回归：`daemon` / `compose` / `run` / `ps` / `validate` / `apply` 除本变更声明的行为外不变；验证：既有测试与 `cargo run -p xtask -- e2e` 全绿
- [x] 5.5 收尾：`openspec validate unify-name-desc --strict` 通过，实现与 28 个 delta 需求逐条对齐、无未实现 SHALL；另需提醒并征得用户确认后，用 openspec-update-change 同步 `add-foreground-run` 工件里的 `id` / 显示名表述；验证：校验命令输出与人工对账记录
