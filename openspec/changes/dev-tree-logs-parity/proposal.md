# Proposal

## Why

`ak dev` 的停机只回收直接子进程：直接子进程被 SIGINT/TERM 杀死后，它派生的孙进程
仍可能继续存活，`ak dev` 已退出（实测单程序忽略信号的孙进程在 `ak dev` 退出 0.22s
后仍在运行 2s）。同时 dev 与 daemon 在复用核心之外仍存在宿主分叉：dev 不落盘、不
轮转、`--no-webui` 单程序继承 stdio 无法被采集，日志管理与进程树语义都不一致。
既然两个宿主共享 `Supervisor`/`ManagedProgram`，进程树与日志管道应回到同一实现，
而不是靠宿主外壳各修各的。

## What Changes

- **整棵受管进程树纳入生命周期**：每个程序（含 dev 单程序）都拥有自己的进程组
  （Linux）/ Job Object（Windows）。停止时先对整组优雅终止，等待**直接子进程回收且
  组内为空**（`stop_timeout` 为整树预算），到期 SIGKILL 整组后再等组空（强制阶段
  封顶）；自然退出时若组内仍有残留，按同一顺序清空后再判终态/重启。运行期不扫
  `/proc`：Linux 用 `kill(-pgid, 0)` 的 `ESRCH` 探针，Windows 等 job 句柄 signaled。
  逃出进程组的后代不覆盖（与 daemon 现有边界一致）；action 子进程不在范围。
- **单程序直通改为双形态**：`ak dev` 自身 stdio 是终端时，单程序跑在 pty/session 上
  （引入 `portable-pty`；字节与窗口尺寸转发、Ctrl+C 由 `ak dev` 接收并转发给前台
  程序组），既保留 TUI/REPL 交互又获得自有进程组与输出采集；`ak dev` 自身 stdio
  非终端时走管道 + 自有进程组 + 原样转发（保持 `isatty=false`）。删除按 `--no-webui`
  在“继承 stdio / 管道采集”之间切换的形态分裂；多程序保持管道 + `[<名>] ` 前缀。
- **日志管道全宿主同源**：所有程序输出都进入共享 pump（内存环形缓冲 + 速率 + 落盘
  + 轮转）；dev 也按 `log` 表轮转配置执行。新增布尔键 `log = { file = true|false }`
  （`log` 表逐字段分层合并；默认 daemon `true`、dev `false`）。dev `file = true` 时
  落盘到 `{声明文件所在目录}/.appkeeper/logs/{name}.out.log|.err.log`，`false` 时只留
  内存 ring + 终端；`file = false` 时轮转参数无意义。webui 控制台日志视图/跟随与
  daemon 同源可用（读 ring）。移除 dev 入口“`log` 表被忽略”的提示与忽略逻辑。
- **与在途日志缓冲改造对齐**：ring 容量沿用
  `byte-budget-log-buffer` 的 `daemon.log_buffer_size` / `log.buffer_size` 字节预算，
  本变更不引入按行上限，也不重新定义缓冲淘汰语义。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `process-management`: 优雅停止与进程树清理——停止等待整棵树退出（组空 / job
  归零）、强制阶段封顶、自然退出清理残留组；dev 单程序同样拥有独立进程组。
- `foreground-run`: 输出与运行身份（双形态单程序直通 + pty、所有程序走 pump、多
  程序前缀）、信号与退出码（Ctrl+C 经 pty 转发、等待整棵树后才退出）、无守护边界
  与零落盘场景（由 `log.file` 决定）、日志表不再被忽略、dev 日志文件位置与轮转。
- `log-management`: 输出捕获与落盘的开关 `log.file`（关闭时仅内存 ring）、dev 宿主
  的落盘目录与轮转复用、`log` 表在 dev 生效；页面日志来源仍为 ring。
- `configuration`: `log` 表新增 `file` 布尔键，逐字段合并、校验（布尔类型）与内置
  默认（`file` 不设时按宿主默认）。

## Impact

- 代码：`src/program.rs`（`SpawnMode` 收敛为 daemon/dev 两形态；进程组/pty 接入；
  `stop` 整树等待与自然退出清理）、`src/platform.rs`（组空探针、Job 等待）、
  `src/supervisor.rs`（宿主策略与 dev 存储决策由解析后的 `log.file` 决定、启动模式
  选择）、`src/pump.rs`（dev 落盘 sink 与终端/ring 组合）、`src/config.rs`
  （`LogOptions.file` 与默认解析）、`src/foreground.rs` / `src/main.rs`（信号转发、
  pty 生命周期、移除忽略提示）、`src/webui_open.rs`（不再涉及变更；Windows `start`
  缺陷已在当前代码修复）。
- 依赖：新增 `portable-pty`（跨平台 pty/ConPTY）。
- 测试与文档：`tests/foreground_dev.rs`、`src/*` 单测、`xtask/src/e2e.rs`、README /
  AGENTS 中 dev 零落盘与输出形态说明。
