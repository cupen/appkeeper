# Tasks

## 1. pump 的可选 sink

- [x] 1.1 把 `pump::start` 的落盘出口改为可选：无文件 sink 时不解析/不创建 `log_dir`、不轮转，
  环形缓冲与订阅者投递照常；守护调用保持原行为。验证：`cargo test` 中 pump/supervisor
  既有 daemon 日志与轮转用例全绿；新增单测断言无文件 sink 下子进程输出进入环形缓冲且
  不产生任何文件。
- [x] 1.2 增加终端回显出口：`Raw`（读到一块字节立即写对应终端流并 flush，半行/无换行输出
  即时可见）与 `Prefixed(name)`（每个完整行写 `[<名>] ` 前缀，与现有前缀输出逐字节一致），
  回显在解析出字节/行时立刻发生、不等待批量 flush；回显写失败不影响环形缓冲。验证：
  新增泵单测（可用可注入的 writer 捕获）断言 Raw 的即时性与 Prefixed 的前缀/残留行 EOF
  flush，且守护用例无回归。

## 2. dev 采集形态与 `--no-webui`

- [x] 2.1 `SpawnMode` 新增 `DevCaptured`（管道、与 `ak dev` 同进程组、按 pid 停止、Raw 回显、
  仅内存 sink），`DevPrefixed` 改走 pump + Prefixed 回显（仍不落盘）；`own_process_group()`
  / 停止方式 / 附着形态按 design D2 的表实现。验证：新增形态判定单测；`tests/foreground_dev.rs`
  的多程序前缀与信号/停止用例通过。
- [x] 2.2 `bootstrap_resolved` 接收采集开关（`dev_cmd` 传 `!no_webui`）：dev 单程序开启时
  `DevCaptured`、关闭时 `DevDirect`，dev 多程序恒为 `DevPrefixed`；控制台启动失败不回滚
  形态。验证：单测断言三种选择；集成测试断言默认单程序 stdout 不是 TTY 且输出仍出现在终端，
  `ak dev --no-webui` 下子进程仍检测到 TTY（`isatty` 探针）且行为与既有直通用例一致。
- [x] 2.3 更新 `ak dev --help`（及 `dev_after_help`）说明默认采集与 `--no-webui` 保留直通/TTY。
  验证：`ak dev --help` 输出包含说明；`main.rs` 帮助相关单测更新通过。

## 3. dev 内存环形缓冲语义

- [x] 3.1 `ProgramStorage::None` 分支用 `daemon.log_buffer_lines`（默认 1000）作为环形缓冲容量
  且 `log_dir` 仍为空/不创建。验证：单测断言容量与 `/api/overview` 的
  `daemon.log_buffer_lines` 同值（默认 1000，推入超过容量的行后 tail 只保留最近容量行）。
- [x] 3.2 断言 dev 缓冲跨程序重启累积、`ak dev` 退出即清空、生命周期事件不进缓冲。验证：
  集成/单测覆盖「重启后再输出仍能看到重启前的行」「新实例看不到旧日志」「日志行不含
  starting/exited 等事件」。
- [x] 3.3 保持零落盘：dev 运行（含采集、控制台操作、重启）后声明目录与 `app_dir` /
  `state_dir` / `log_dir` 无新增文件或目录变化；声明 `log` 表仍被忽略并打印一次说明。验证：
  `tests/foreground_dev.rs` 现有零落盘断言扩展覆盖默认采集与重启路径。

## 4. 控制台日志端点与 WS

- [x] 4.1 `dev_capability_denial` 去掉 `GET /api/programs/{name}/logs`，保留移除/apply/pending 的
  403；更新路由注释与能力门测试表。验证：`cargo test` 中能力门单测断言仅剩的拒绝项与
  dev logs 无会话 401/有会话 200。
- [x] 4.2 dev 日志端点与 WS 订阅走与守护同一路径：`GET /api/programs/{name}/logs` 返回
  `{program, lines}` 的 out/err tail（未知程序 404、非法 stream 400）；`/ws` 订阅先补发
  tail 再 follow，批量帧/Gap 语义不变。验证：`src/web.rs` 新增 dev 宿主用例断言上述状态
  码、字段形状与订阅顺序；`xtask/src/e2e.rs` 的 dev webui 段把 logs 404 改为 200 并补一次
  日志 tail/follow 断言。
- [x] 4.3 更新 `README.md` 开发模式一节：默认可查看程序日志（仅内存、退出即清）、单程序
  stdout/stderr 不再 TTY、`--no-webui` 保留 TTY 直通。验证：按文档在临时目录执行
  `ak dev` 与 `ak dev --no-webui`，输出与说明一致。


## 5. 前端日志面板

- [x] 5.1 `program-detail.ts` 在 dev 也渲染 `ak-log-viewer`，删除 dev 日志占位分支与
  `.log-note` 样式；`devMode` 在移除/动作入口的收敛逻辑保留。验证：组件测试断言 dev 下
  出现 `ak-log-viewer`、不出现「dev 模式不采集程序输出」，daemon 用例不回归；更新
  `dev-mode.test.ts` 中对应断言。
- [x] 5.2 前端三连：`pnpm exec tsc --noEmit && pnpm test && pnpm build`，随后 `cargo build`
  使二进制嵌入新前端。验证：命令全部通过。

## 6. 全量回归与集成验证

- [x] 6.1 后端回归：`cargo fmt --all --check`、`cargo test --workspace`；确认 daemon 日志
  落盘/轮转、`ak log`、控制面 `/v1` 与 dev 既有契约（退出码、信号、动作、403 能力门）
  均无回归。
- [x] 6.2 端到端：`cargo run -p xtask -- e2e`（含 playwright 浏览器段）通过；用浏览器或
  curl 手工核对默认 dev 下单/多程序详情页的 out/err tail 与 follow。
- [x] 6.3 发布构建：`cargo build --release`；确认 Windows cfg 路径（管道/进程组判定、无
  unix 专属调用）无警告。验证：构建成功且相关 cfg 单测通过。

## Workflow follow-up

- 评审通过后归档该 change（`openspec archive dev-webui-program-logs --yes`），并用
  `openspec validate --specs` 确认主规范无损合入。
