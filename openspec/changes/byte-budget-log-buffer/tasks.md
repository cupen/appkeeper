# Tasks

## 1. 环形缓冲字节预算（pump）

- [x] 1.1 将 `pump::Ring` 改为每程序共享字节预算状态：out+err 共享同一预算与全局到达顺序队列，流句柄保留 `tail` / `subscribe` / `rate` / `reset_rate` 行为（tail 按流过滤、订阅者按流投递、速率按行计数）；`ManagedProgram` 的 out/err 句柄与泵线程接入同一程序缓冲。验证：新增/更新 Ring/pump 单测覆盖 out/err 共享预算、跨流按最旧淘汰、tail 返回最近 N 行、订阅者按流收行、速率不变；既有 pump 批处理/EOF 尾行测试通过。
- [x] 1.2 实现超限淘汰与超长行截断：行文本按 UTF-8 字节计数（换行不计），从最旧整行淘汰，单行超过预算只保留行首合法 UTF-8 前缀并清掉更旧行；内存缓冲/订阅者使用截断后文本，文件 sink 与终端回显（dev）保留完整原文；淘汰/截断不阻塞排空。验证：pump 单测覆盖多字节 UTF-8 边界、极小预算、磁盘文件原文完整、订阅者收到截断行、跨流淘汰顺序；firehose 相关现有测试通过。

## 2. 配置键、解析与校验（config）

- [x] 2.1 daemon 配置新增 `log_buffer_size`（尺寸字符串，默认 `"2MB"`，`parse_size` 解析并校验 > 0，保留用于 `config --get`/模板回显的尺寸字符串）；移除 `log_buffer_lines` 活字段并加定向移除错误（load、`ak validate`、`ak config --set/get/delete` 都提示改用 `log_buffer_size`）；`DAEMON_KEYS` 白名单、`config --set` 尺寸解析、`config --init` 模板与 `--get` 默认回显更新。验证：config 单测覆盖默认 2MB、合法/非法尺寸（0、负数、未知单位）、旧键定向错误、set/get/delete/init 模板行为；`cargo test` 通过。
- [x] 2.2 `LogOptions` 新增 `buffer_size`（尺寸字符串 > 0；内联/section 等价），按 `program > [app] > [app-default]` 逐字段合并并解析为 `ResolvedProgram.log_buffer_bytes: Option<u64>`；`[app-default]`/app 层非法值在校验期拒绝；`daemon.log_buffer_size` 作为更下一层默认。dev 的声明解析同样产出该字段，且 `ignores_log_table` 只在存在 `max_size`/`keep` 时触发（只写 `buffer_size` 时不打印轮转忽略提示）。验证：config 单测覆盖四层优先级、dev 声明与 `-c` `[app-default]` 覆盖、非法值拒绝、旧「整表忽略」行为更新。
- [x] 2.3 生效预算在程序创建/重建时定型：`ManagedProgram` 以生效字节预算构造共享 Ring（`ResolvedProgram.log_buffer_bytes.unwrap_or(daemon 全局字节数)`；dev 兜底 2MB），覆盖 daemon/dev/run/apply/reload 等全部构造路径；配置重载不追溯调整已运行程序的既有缓冲。验证：supervisor/program 单测覆盖 daemon 全局与程序覆盖取值、dev 覆盖、重载后已有缓冲不变与新程序取新值；全部构造路径可编译。

## 3. 投影与数据面

- [x] 3.1 `DaemonInfo` 字段改为 `log_buffer_bytes: u64`（全局默认的解析字节数），删除 `log_buffer_lines`；`ProgramInfo` 新增 `log_buffer_bytes: u64`（程序生效预算）；`/v1/status`、`/v1/programs`、`/api/overview` 与 WS 快照由同一构造器同源输出，dev 同样填充。验证：server/web 单测断言三处字段值与同源；旧字段不再出现；dev 覆盖值正确。

## 4. 前端日志面板

- [x] 4.1 更新 `webui/src/lib/types.ts` 与日志查看器：移除 `daemon.log_buffer_lines`，读取当前程序投影 `log_buffer_bytes`（缺失时回退 daemon 全局或省略，不伪造）；工具栏显示保留行数 + 该程序生效字节上限（可读字节单位），不再比较行数与字节；查看器本地上限 5000 行保持；更新所有测试夹具（app-shell/dashboard/console/info-dialog 等）。验证：`pnpm exec tsc --noEmit && pnpm test` 通过；组件测试覆盖字节上限标注与程序覆盖显示。
- [x] 4.2 前端三连与嵌入：`cd webui && pnpm exec tsc --noEmit && pnpm test && pnpm build`，随后 `cargo build`。验证：命令全部通过。

## 5. 文档、端到端与全量回归

- [x] 5.1 更新 `README.md`（配置键 `log_buffer_size` / `log.buffer_size`、默认 2MB、旧键移除、投影字段 `log_buffer_bytes`、dev 说明）与 `ak dev --help`/相关注释中的按行/旧键描述。验证：文档中的示例配置可被 `ak validate` 接受；`ak dev --help` 与示例一致。
- [x] 5.2 更新 `tests/foreground_dev.rs` 与 `xtask/src/e2e.rs` 的断言：dev 每程序共享字节预算、声明覆盖、截断/零落盘；投影 `log_buffer_bytes` 替代 `log_buffer_lines`，UI 字节上限标注；清理旧断言。验证：`cargo test` 与 `cargo run -p xtask -- e2e` 通过。
- [x] 5.3 全量回归：`cargo fmt --all --check`、`cargo test --workspace`、webui 三连、`cargo build --release`、`cargo run -p appkeeper-bench -- --case firehose --duration 10`；确认 daemon 日志落盘/轮转、`ak log`、dev 采集/零落盘、Gap/批量帧与吞吐无回归。验证：全部通过并记录日志路径。

## Workflow follow-up

- 评审通过后归档本 change（`openspec archive byte-budget-log-buffer --yes`），并用 `openspec validate --specs` 确认主规范无损合入。
