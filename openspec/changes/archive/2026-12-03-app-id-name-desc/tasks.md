## 1. 配置模型与解析

- [x] 1.1 `AppMeta` 新增 `id` / `name` / `desc`，`description` 改为拒绝哨兵：解析得到即报错并给出 `desc = "…"` 改写片段；验证：config 单测断言错误文本含旧键名与改写片段
- [x] 1.2 `resolve_record` 校验：`id` 与记录文件名一致（不一致时指明两者与两种修复方式）；`name` 去首尾空白后非空、单行、不超过 128 字符、无控制字符；`desc` 不超过 2048 字符、除换行外无控制字符；散装记录出现 `id` / `name` 被拒；验证：单测逐一覆盖 configuration「app 配置」「校验规则」与本变更新增的场景
- [x] 1.3 `ResolvedApp` 新增 `display_name`、`description` 改名 `desc`，并贯通 `registry::ListedApp`、`supervisor::AppRecord`、`merge_staged` 等全部构造点；验证：`cargo build` 通过，既有测试改编后通过
- [x] 1.4 `APP_EXAMPLE_SAMPLE` 改为依次给出 `id` / `name` / `desc` 的三段注释样例，说明 `id` 须等于注册记录文件名，且不含 `description`；验证：单测断言样例文本
- [x] 1.5 `render_declaration_with_vars`：声明的 `[app] id` 与传入的 app id 不一致即报错并指明两者；验证：单测覆盖一致通过与不一致报错

## 2. 注册命名与 CLI 旗标

- [x] 2.1 新增纯函数 `app_id(explicit, declared, fallback)`（`--id` > 声明 `id` > 目录名 / 可执行文件名），接入 `registry::add_config`、`add_scaffold` 与 `main.rs` 的 `compose_up_app_name`；声明 id 与最终 id 不一致时在写文件或建链接之前报错；验证：registry 与 main 单测覆盖 app-registry「注册应用（compose）」「声明式编排（compose up）」的新增场景
- [x] 2.2 `AddOptions` 的 `name` 改为 `id`、新增 `display_name`、`description` 改为 `desc`；`apply_flags` 写 `name` / `desc`，显式 `--id` 且配置未声明时写 `id`，不再写 `description`；验证：单测断言部署文件 `[app]` 表的落键结果
- [x] 2.3 `render_scaffold`：compose 形态恒写 `id`，`--name` / `--desc` 给出时写入；run 形态仅 `--desc` 给出时写只含 `desc` 的 `[app]` 表；验证：单测断言两种脚手架文本
- [x] 2.4 clap 定义：`compose` 提供 `--id` / `--name` / `--desc`，`compose up` 仅新增 `--id`（显示名与描述随声明文件生效，沿用「仅五类旗标」规则），`run` 提供 `--id` / `--desc`（移除 `--name` / `--description`）；同步 `compose_up_form_end`、`compose_up_tweak_flags` 与 compose 旗标解析；`client.rs` 把新旗标映射到既有请求字段；验证：`cargo test -p appkeeper` 的解析测试通过，`ak run --name x -- true` 以退出码 2 报未知参数
- [x] 2.5 帮助文本、错误信息与成功输出统一使用「app id」用语，compose 成功输出在有显示名时一并列出；验证：相关帮助与输出单测断言

## 3. 运行态与投影

- [x] 3.1 `AppRecord` 携带 `display_name` / `desc`；`ProgramInfo` 新增 `app_name`（serde default；散装程序与未声明者为 null），`description` 取值改为 `desc`；验证：server 单测断言 `/v1/status` 程序行的 `app`、`app_name`、`description`
- [x] 3.2 `detect()` 在发布 pending 的同一临界区就地刷新已存在 app 的 `display_name` / `desc`，解析失败的记录不刷新；验证：supervisor 单测——仅改 `name` 后重扫，pending 为空、pid 不变、投影 `app_name` 为新值

## 4. CLI 表格

- [x] 4.1 引入 `unicode-width`，表格列宽改按显示宽度计算；验证：单测用含中文的单元格断言列边界对齐
- [x] 4.2 APP 列渲染 `显示名 (id)`，未声明显示名时仅 `id` 且输出与原先逐字节一致；`ps --all` 离线清单同规则；验证：shell 单测覆盖在线与离线两种形态
- [x] 4.3 描述单元格取 `desc` 首行，超过 60 个显示列截断并加 `…`；验证：单测覆盖多行 `desc` 与超长 `desc`

## 5. webui

- [x] 5.1 `lib/types.ts` 镜像新增 `app_name` 与 `description`；新增 `appLabel` / `appSecondary` helper；验证：`pnpm exec tsc --noEmit` 与 helper 单测通过
- [x] 5.2 侧栏树、总览分组标题、程序表 APP 单元格、App 概况标题区（完整显示 `desc`）与移除确认文案改用 helper，路由与全部操作仍用 app id；验证：组件单测断言四处渲染且重名 app 可区分，`pnpm test` 通过
- [x] 5.3 前端三连后重新 `cargo build` 以嵌入新的 `dist/`；验证：`pnpm exec tsc --noEmit && pnpm test && pnpm build` 与随后的 `cargo build` 均成功

## 6. 集成测试与文档

- [x] 6.1 xtask e2e：既有 `--name` / `--description` 用例改为新旗标；验证：`cargo run -p xtask -- e2e` 通过
- [x] 6.2 xtask e2e 新增场景：声明 id 一致 / 不一致、`--name` 落点与脚手架恒写 `id`、旧键 `description` 被拒、`ps` 的 APP 列、仅改 `name` 不产生 pending、`/api` 与 `/v1` 同源携带 `app_name`、webui 侧栏显示名；验证：`cargo run -p xtask -- e2e`（含浏览器段）通过
- [x] 6.3 README：旗标说明、配置示例与迁移说明（标注 BREAKING）；验证：README 中不再出现 `compose --name` / `run --name` / `description =` 的旧用法
- [x] 6.4 全量门禁：`cargo test --workspace`、`cargo run -- validate`、`cargo run -p xtask -- e2e`、webui 三连；验证：均退出 0
