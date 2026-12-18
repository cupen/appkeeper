# Proposal

## Why

`ak dev` 已经自带与守护同源的内嵌控制台，但程序日志是唯一被明令关闭的部分：
`GET /api/programs/{name}/logs` 返回 404、「dev 模式不采集程序输出，请在终端查看」。
根因不在控制台，而在 `ak dev` 根本不采集输出——单程序 `DevDirect` 直接继承终端
stdio（无 pump、环形缓冲恒空），多程序 `DevPrefixed` 也只把行转发到终端。于是同
一个日志面板、同一套环形缓冲与 WS 日志帧在守护上可用、在 dev 上不可用，开发时
要么切回终端翻滚动条，要么切到守护才能看日志。

守护侧可复用的部分（pump 环形缓冲、日志端点、WS 日志帧、前端 `ak-log-viewer`）
都已存在；这次只需补上 dev 的采集源，并按 dev 的既有边界把落盘关掉。

## What Changes

- **dev 默认启用采集**：控制台开启（默认）时，dev 的所有程序都改为管道采集——复用
  daemon 的 pump 与环形缓冲，同时把输出回显终端。**BREAKING** 单程序 stdout/stderr
  不再继承终端（子进程不再检测到 TTY；stdin 仍继承），以换取可查看的日志。
- **只采集、不落盘**：dev 不写 `*.out.log` / `*.err.log`、不轮转、不建目录，声明
  的 `log` 表继续忽略；`ak dev` 退出后日志消失，零落盘契约不变。
- **`--no-webui` 保留直通**：关闭控制台时没有查看者，单程序继续继承终端 stdio
  （保留 TTY 与行缓冲）；多程序维持逐行 `[<名>] ` 前缀。
- **终端回显不降级**：单程序把子进程输出字节流即时写回终端（无换行的进度条/提示
  照旧即时可见），完整行同时进环形缓冲；多程序前缀行不变。
- **控制台与 daemon 一致**：dev 的日志端点返回与 daemon 同形状的
  `{program, lines}`；WS 在 dev 同样支持「先补 tail 再 follow」的日志订阅，批量帧
  与「跳过 N 行」标记语义不变；详情页在 dev 直接渲染 `ak-log-viewer`，移除
  「不采集程序输出」的占位说明。日志仍只要子进程 stdout/stderr，生命周期事件继续
  只写终端 stderr，不进 webui。
- **不变的部分**：daemon 行为与日志落盘/轮转不变；dev 不提供 `/v1`、不联系守护、
  `remove`/`apply`/`pending` 仍 403、不写 `app_dir`/`state_dir`/`log_dir`；退出码、
  信号停机、自定义动作、`-v` 内部日志行为不变。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `foreground-run`: 默认（控制台开启）下 `ak dev` 采集程序输出进内存环形缓冲并回显
  终端；单程序 stdout/stderr 由直通改为管道（`--no-webui` 仍直通）；新增 dev 日志
  采集与回显要求；零落盘、不写日志文件、`log` 表忽略的既有边界不变。
- `webui-api`: dev 宿主的日志端点不再 404，返回与 daemon 同形状的日志 tail；WS 在
  dev 同样支持日志订阅与 follow；日志来源仍是 pump 环形缓冲，能力门只保留移除/
  apply/pending 三项拒绝。
- `webui-ui`: dev 详情页直接显示与 daemon 相同的日志查看器（out/err 切换、tail、
  follow），移除 dev 日志占位说明，不增加 dev 专属提示。

## Impact

- 代码：
  - `src/program.rs`：`SpawnMode` 的 dev 形态拆分「stdout/stderr 附着」与「是否
    独立进程组」两轴，新增管道采集 + 终端原始字节回显路径；环形缓冲写入统一走
    pump（不传落盘路径/轮转参数）。
  - `src/supervisor.rs`：dev 模式选择加入「采集是否启用」（控制台开关），单程序
    多路复用无前缀原始回显、多程序保持前缀行；环形缓冲容量沿用 daemon 默认。
  - `src/main.rs`：把 `--no-webui` 的采集开关传给 `Supervisor` 构造。
  - `src/web.rs`：dev 能力门去掉日志端点 404；日志端点与 WS 日志订阅对两个宿主
    走同一处理路径。
  - `webui/src/views/program-detail.ts`：dev 渲染 `ak-log-viewer`，删除占位说明
    及相关样式。
- 测试：dev 采集/回显/零落盘的集成用例；`--no-webui` 单程序 TTY 保留用例；dev 与
  daemon 日志端点/WS 帧语义一致性用例；前端 dev 详情页组件用例；既有 dev 能力门
  用例更新（logs 由 404 变 200 且不带会话仍 401）。
- 依赖：不新增。
- 文档：`README.md` 开发模式一节更新日志查看能力与 `--no-webui` 的差异。
