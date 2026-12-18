# Design

## Context

见 `proposal.md` 的 Why。相关的现有结构：

- `ak dev` 的编排、状态投影、控制台路由与守护同源（`Supervisor` + `Host::Dev`），
  程序输出附着形态由 `program.rs::SpawnMode` 表达：`DevDirect` 继承终端 stdio、
  `DevPrefixed` 管道逐行转发加前缀且不写盘、`Daemon` 管道 + pump 落盘。
- `pump` 已是「排空管道 → 分行 → 环形缓冲 →（可选）落盘轮转 + 订阅者投递」的唯一
  实现；环形缓冲与 `subscribe_logs` 的 WS 帧路径已经宿主无关，dev 只是环形缓冲
  一直为空。
- `bootstrap_resolved` 在 `ProgramStorage::None` 下给 dev 程序一个容量 1 的环形
  缓冲（当前没有日志源，容量无关紧要）。
- `web.rs` 的 dev 能力门显式把 `GET /api/programs/{name}/logs` 挡成 404；前端
  `program-detail.ts` 在 dev 模式下用占位说明替换 `ak-log-viewer`。

## Goals / Non-Goals

**Goals:**
- dev 与守护共用同一条输出排空/分行/环形缓冲/订阅链路，不出现第二套日志实现。
- 默认 dev 单/多程序都可从控制台查看 out/err 的历史 tail 与 follow；仍不落盘。
- 终端回显保持现有体验：单程序无前缀且原始字节即时可见，多程序逐行前缀不变。
- `--no-webui` 时单程序保持继承 stdio（TTY）。

**Non-Goals:**
- 不引入 PTY/ConPTY，不恢复单程序的 stdout/stderr TTY。
- 不让 dev 写日志文件、读日志文件或支持 `log` 表轮转；不新增配置键。
- 不改 daemon 的采集/落盘/轮转与 `ak log` 行为；不把生命周期事件纳入控制台日志。
- 不为 dev 增加 `--v` 之外的内部日志出口；不改退出码、信号停机、动作执行。

## Decisions

### D1 复用 pump，把「落盘」与「终端回显」变成可选 sink

在 `pump` 层抽象两个可选出口，环形缓冲始终写入：

- 落盘 sink：守护传 `log_dir + max_size + keep`（现状）；dev 传「无」——不创建文件、
  不轮转，`log` 表仍被忽略。
- 终端回显 sink：无（守护）/ `Raw`（dev 单程序：每读到一块字节立即写对应终端流
  并 flush）/ `Prefixed(name)`（dev 多程序：每个完整行写 `[<名>] ` 前缀，与现有
  `prefixed_line_handler` 输出逐字节一致）。

回显在解析出字节/行时立刻发生，不等待批量 flush（否则高速输出时终端会滞后到
256KB 批满）；环形缓冲与（守护的）落盘仍沿用现有批量提交。终端回显与环形缓冲
写入发生在同一个泵线程，回显写失败忽略，环形缓冲照常推进。

**为什么**：分行、残留行 flush、慢订阅者丢弃/Gap 等语义只有一份，若 dev 另写一套
read_until + 手工 push，容易与 pump 的尾行/批量语义漂移。**备选**：保留
`DevPrefixed` 的 `spawn_line_reader` 并额外 `ring.push`，以及给 `DevDirect` 新写
reader——被否：三处重复。

### D2 增加 `SpawnMode::DevCaptured`，而不是拆两个布尔轴

`SpawnMode` 仍是封闭的四态附着形态表：

| 形态 | stdio | 进程组 | 停止 | 回显 | sink |
|---|---|---|---|---|---|
| `Daemon` | 管道 | 自有 | 进程组 | 无 | 文件+轮转 |
| `DevDirect` | 继承 | 同 `ak dev` | 按 pid | 终端直通 | 无 |
| `DevCaptured`（新） | 管道 | 同 `ak dev` | 按 pid | Raw | 环形缓冲 |
| `DevPrefixed` | 管道 | 自有 | 进程组 | Prefixed | 环形缓冲 |

`DevCaptured` 只用于「dev + 单程序 + 控制台开启」：保留与 `ak dev` 同组，使终端
Ctrl+C 仍直接送达子进程（现有语义），只把 stdout/stderr 从继承换成管道采集。
单程序不新开进程组、按 pid 停止的既有语义不变。

**为什么**：附着形态是有限组合，显式枚举比两个正交轴更不容易产生非法组合，也
延续现有 `own_process_group()/stops_by_pid()` 判定点。**备选**：把「stdout 是否
管道」「是否独立进程组」拆成字段——组合更多，测试面更大。

### D3 采集开关由 `--no-webui` 决定，在 bootstrap 时定型

`dev_cmd` 在构造/启动前就知道 `no_webui`，把 `capture = !no_webui` 传给
`bootstrap_resolved(app, capture)`（仅 dev 入口调用，守护路径不经它）。定型规则：

- 守护 → `Daemon`；
- dev 单程序：`capture` → `DevCaptured`，否则 `DevDirect`；
- dev 多程序：恒为 `DevPrefixed`（管道 + 前缀回显；`capture` 为真时环形缓冲同时
  写入，关闭控制台时即便写了也无观察者，行为不可见）。

控制台绑定失败/线程起不来只告警、不回滚采集形态（此时程序已在运行，终端回显与
环形缓冲无害）。**为什么**：开关必须在程序首次 spawn 前确定；把它作为 bootstrap
入参，避免在 `Arc<Supervisor>` 上开可变标志。**备选**：给 `Supervisor` 加
`AtomicBool` 再在 spawn 时读取——状态可变、时序依赖更重。

### D4 dev 环形缓冲容量用守护默认值

`bootstrap_resolved` 的 `ProgramStorage::None` 分支不再用容量 1，而用
`st.config.daemon.log_buffer_lines`（dev 的 `DaemonConfig::default()` 下即默认
1000）；`log_dir` 仍留空、不解析/不创建目录。投影 `daemon.log_buffer_lines` 本来
就取同一字段，控制台的 tail 上限标签与实际容量一致。dev 不读取 `[daemon]` 配置
（`-c` 仍只取 `[app-default]`），不新增配置键。

### D5 控制台侧只删掉日志的 404 能力门

- `dev_capability_denial` 去掉 `GET /api/programs/{name}/logs`，其余三项
  （/api/apps/{name}/remove、/api/programs/{name}/remove、/api/apply、
  /api/pending）不变。
- `program_logs` 与 `ws` 的 `subscribe_logs` 已经按 `p.ring(stream)` 读取且无宿主
  分支，环形缓冲有数据即自然工作；先补发 tail 再 follow、批量帧、Gap 标记全部
  沿用守护同一路径。日志端点仍在会话守卫内（无会话 401），未知程序 404、非法
  stream 400 由既有处理器给出。

**为什么**：实现最小且保证与守护同一份语义；任何 dev 专属日志分支都会造成漂移。

### D6 前端移除 dev 日志占位

`program-detail.ts` 一律渲染 `<ak-log-viewer .program=...>`，删除 `devMode`
日志分支与 `.log-note` 样式；`devMode` 在移除/动作等入口的收敛逻辑保留。对应
组件测试改为断言 dev 下出现 `ak-log-viewer`、不出现占位说明，并保留 daemon 用例。

## Risks / Trade-offs

- **单程序默认失去 stdout/stderr TTY**（已接受）→ 在 `README.md`、`ak dev --help`
  与 foreground-run 规范中明示；`--no-webui` 是保留 TTY 的出口；子程序出现块缓冲
  （管道）导致的输出滞后属预期，不是缺陷。
- **终端回显可能反压泵** → 回显同步写在泵线程，终端停读时管道排空会停（与现有
  `DevDirect` 继承终端 / `DevPrefixed` 逐行写终端的表现一致）；本次不引入丢弃或
  无界排队。守护「输出排空零反压」约束的是守护日志链路，不受影响。
- **环形缓冲容量与投影不一致回归** → D4 让两者同源取
  `daemon.log_buffer_lines`，并加单测断言容量==投影字段。
- **现有测试与 spec 断言反转**（dev 单程序是 DevDirect、logs 404、WS 不推日志帧、
  前端占位说明）→ 在 tasks 中显式列为修改点，逐条改为新契约并保留守护侧不变
  断言。
- **多程序在 `--no-webui` 下仍写环形缓冲** → 无观察者、无副作用；不为不可见差异
  增加分支。
- **零落盘被破坏** → pump 的无落盘 sink 不触碰 `log_dir`，保留/新增「dev 运行后
  app_dir / state_dir / log_dir 与声明目录无新增」集成断言。

## Migration Plan

无数据、配置或协议迁移。行为变化只在默认 `ak dev`（单程序 stdout/stderr 不再是
TTY）；回退即撤销本次变更，无残留状态。发布说明需点明 `--no-webui` 的 TTY 差异与
dev 日志仅内存。

## Open Questions

无。
