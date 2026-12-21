# Design

## Context

见 `proposal.md` 的 Why。相关现状：

- `src/pump.rs` 的 `Ring` 是**每流一个**的 `VecDeque<String>` + 行数上限
  `cap`（`daemon.log_buffer_lines`，默认 1000），订阅者按流投递、`RateCounter`
  按行计数；`ManagedProgram` 持有 `out_ring`/`err_ring` 两个独立 `Arc<Ring>`，
  由两个 pump 线程分别 `push_batch`。
- `daemon.log_buffer_size` 目前不存在；`daemon.log_buffer_lines` 贯穿配置解析、
  `ak config --set/get/delete/init`、`/v1` 与 `/api`/WS 投影（`DaemonInfo`）以及
  Web 控制台日志工具栏（`log-viewer.ts` 取 `daemon.log_buffer_lines` 与本地
  `MAX_ENTRIES=5000` 比较）。dev 的 ring 容量取 `DaemonConfig::default()` 的
  行数默认值，声明里的 `log` 表整体被忽略（`ignores_log_table`）。
- `log` 表（`LogOptions`）已有 `max_size`/`keep`，按 `program > [app] >
  [app-default]` 逐字段合并；`ResolvedProgram` 携带 `log_max_size`/
  `log_rotate_keep`，在程序创建时交给文件 sink。`ProgramInfo`/`DaemonInfo` 在
  `src/server.rs` 唯一构造，同步到 `/v1/status`、`/v1/programs`、`/api/overview`
  与 WS 快照。

## Goals / Non-Goals

**Goals:**
- 每个程序的内存日志缓冲由**字节预算**约束（out+err 合计，默认 2MB），可全局配置
  并按程序覆盖；daemon 与 dev 共用同一套缓冲语义与端点。
- 超限淘汰最旧整行；单行超限保留行首；tail/follow 一致，磁盘/终端原文不变。
- 配置、投影、UI 一致反映新的生效值；旧按行配置被明确拒绝并给出迁移提示。

**Non-Goals:**
- 不改日志文件落盘/轮转（`log.max_size`/`keep`、`daemon.out.log`）和 `ak log`
  的协议/行数参数语义；不改订阅者 Gap/批量帧、速率指标的既有语义。
- 不把按字节上限应用到 daemon 自身进程日志、前端本地缓冲的 5000 行限制、或
  `tail=N` 的返回值单位（仍按行）。
- 不做旧配置的自动行→字节换算；不追求把分配器/字符串结构开销计入 2MB 的严格 RSS
  上界（预算按日志文本字节计）。
- 不把运行中程序的缓冲追溯缩放到新上限（创建/重建时定型，见 D5）。

## Decisions

### D1 每程序一个共享字节预算，按流暴露 tail/订阅/速率

用一个程序级共享状态承载 `out` 与 `err` 的日志行，保证「合计不超过预算」与「按
到达顺序跨流淘汰」是同一个锁下的事实；对外仍以每流句柄提供 `tail`、`subscribe`、
`rate`：

- 共享状态保存一个全局到达顺序的 `VecDeque<Entry { stream, text }>`（以及按流
  分开的订阅者列表）；`Push` 以程序预算（`u64` 字节）为准，按每行 `text` 的
  UTF-8 字节数记账（换行符不计）。淘汰从队首（最旧）弹出，无论它属于 out 还是
  err；`tail(stream, n)` 从队尾过滤该流取最近 N 行。
- `Ring`/流句柄保留现有 `tail`、`subscribe`、`rate`、`reset_rate` API 形状（内部
  改指向共享状态并带 `Stream` 标识）；`rate` 仍按行计数（不受截断/淘汰影响）。
- 单行超过预算：先清空该程序缓冲中所有既有行，再把该行截断为不超过预算的合法
  UTF-8 前缀（`floor_char_boundary` 语义；预算极小导致前缀为空也合法）存入；
  订阅者收到的投递行同样使用截断后的文本，磁盘文件与终端（在 pump 层）继续使用
  原始完整行。普通行只做「必要时从队首淘汰直到能容纳」，不截断。
- 文件 sink 的写入仍使用 pump 的原始 batch；`ring.push_batch` 只对内存缓冲与
  订阅者做截断/淘汰。空行、尾部残留行（EOF in pump）按现有规则进入缓冲。
- 为什么不用两个独立 ring + 共享计数器：跨流「全局最旧」淘汰需要同时访问两流
  队列，双锁协调会引入锁序/并发复杂度；单共享状态在一个程序内串行化两个 pump
  线程的提交，锁粒度仍是每程序（无全局锁）。代价是同一程序 out/err 的提交竞争
  同一把锁，由词条内拷贝/淘汰的 O(1) 摊销与 firehose bench 兜底验证。

**备选**：每个流各自 2MB（被否，用户选每程序合计）；共享计数器 + 两 ring 各自
淘汰（被否，无法保证跨流真正淘汰最旧行）。

### D2 配置模型

- `[daemon] log_buffer_size`：尺寸字符串，默认 `"2MB"`；`config::parse_size`
  解析（KB/MB/GB 为 1024 进制，纯数字为字节），必须 `> 0`。`DaemonConfig` 保留
  字符串形式（用于 `config --get`/模板回显），运行时经 helper 解析为字节；校验
  （load、`ak validate`、`ak config --set` 写后整体校验）失败即拒绝启动/写入。
- `[program.<名>.log] buffer_size`（`LogOptions` 新增字段，内联/section 等价）：
  尺寸字符串，必须 `> 0`；按 `program > [app] > [app-default]` 逐字段合并，解析
  为 `Option<u64>`（`ResolvedProgram` 新字段，serde default 兼容既有记录）。合并
  由 `resolve_program` 完成，与 `max_size`/`keep` 相同路径；dev 用
  `resolve_declaration_for_run` 得到同一字段。
- 生效预算 = `ResolvedProgram.log_buffer_bytes.unwrap_or(daemon.log_buffer_size
  字节)`；dev 的 `DaemonConfig::default()` 给出内置 2MB，且声明层（含 `-c` 的
  `[app-default]`）已解析进 override；`[daemon] log_buffer_size` 不被 dev 读取。
- 旧键 `log_buffer_lines`：从 `[daemon]` 活字段表中移除，但保留一个
  「已移除键」解析/校验入口（与 host/port 的定向报错同一模式），错误信息明确
  给出 `log_buffer_size` 替代；`DAEMON_KEYS` 白名单换键，`parse` 走尺寸解析，
  `config --get` 打印配置/默认的尺寸字符串，`config --delete` 同样拒绝旧键；
  `config --init` 模板改为渲染 `log_buffer_size = "2MB"`（带说明，不再出现旧键）。
- `ignores_log_table`（dev 提示）只看 `max_size`/`keep` 轮转字段是否存在；只写
  `buffer_size` 不打印「轮转被忽略」说明。dev 的 `log` 表轮转字段仍被丢弃；内存
  预算保留。
- 上限在程序对象创建/重建时定型（ring 构造入参从 `ring_cap: usize` 改为
  `log_buffer_bytes: u64`）；运行中重载改值不追溯已有程序，程序重启/重建后生效
  （与当前上限的创建期语义一致，写入规范）。

### D3 投影

- `DaemonInfo.log_buffer_lines` → `DaemonInfo.log_buffer_bytes: u64`：daemon
  配置 `log_buffer_size` 解析后的字节数（dev 为内置 2MB）；`log_buffer_lines`
  字段从结构体中删除（三处投影同步消失）。
- `ProgramInfo` 新增 `log_buffer_bytes: u64`：该程序生效预算（含覆盖）；由
  `ManagedProgram` 在构造时保存的生效预算经访问器提供，`program_info_state`
  填值。`/v1/status`、`/v1/programs`、`/api/overview`、WS 快照共用
  `ProgramInfo`/`DaemonInfo`，无额外拼装路径。
- 前端类型去掉 `daemon.log_buffer_lines`，加 `daemon.log_buffer_bytes` 与
  `program.log_buffer_bytes`；工具栏不再拿守护行数与查看器 5000 行比较，改为取
  当前程序的生效字节上限并按可读字节格式展示（如 `2.0 MB`）。程序投影缺失时
  回退到 `daemon.log_buffer_bytes`（旧快照/瞬时未加载）或省略上限，不伪造值。
- `tail=N` 端点/CLI 仍按行；响应可能少于 N 行（预算淘汰自然结果）。

### D4 兼容与迁移

- `daemon.log_buffer_lines` 的配置与 API 字段都是**显式移除**：不静默忽略、不做
  行→字节换算（语义不可等价映射）；错误信息给出 `log_buffer_size` 写法。
- 新增 `ProgramInfo.log_buffer_bytes` 与 `DaemonInfo.log_buffer_bytes` 为字段
  替换/新增；旧消费者忽略未知字段可读，读取旧 `log_buffer_lines` 的消费者需随
  本次发布迁移。README 与 `ak dev --help` 的 `log` 表说明同步更新。

### D5 测试与验收路径

- Ring 单测：共享预算、out/err 跨流淘汰顺序、单行超限行首截断（含多字节 UTF-8
  边界与极小预算）、tail/follow 一致、磁盘/终端原文、订阅者 Gap/批量不变、速率
  按行计数不变。
- 配置单测：尺寸解析/>0、优先级四层 + daemon 全局兜底、dev 声明与 `-c`
  `[app-default]` 覆盖、非法值、旧键在 TOML/validate/config set/get/delete 的
  定向错误、init 模板。
- 投影/前端：三处投影同源断言、dev override 值；组件测试覆盖工具栏字节上限与
  程序覆盖显示；`xtask` e2e 适配旧字段删除与新字段断言。
- 回归：daemon 轮转/落盘、`ak log`、dev 日志采集/零落盘、Gap/批量帧、firehose
  bench 吞吐与完整性。

## Risks / Trade-offs

- [共享预算下某一流洪水会挤掉另一流旧日志] → 已由需求接受；淘汰按全局到达顺序，
  规范与测试锁定，不按流预留分区。
- [字节预算只计文本，不含 String 结构与分配器开销] → 规范明示按 UTF-8 文本字节
  计；实际 RSS 可能略高于 2MB，属可接受近似上界。
- [两泵线程共享程序级锁可能增加竞争] → 锁粒度是每程序；firehose bench 验证吞吐
  与完整性不回归；若成为瓶颈按 D1 备选拆锁不改变外部语义。
- [单行超预算截断对 tail/follow 与磁盘不一致的边界] → 规范明确「缓冲/订阅者截断、
  文件/终端原文」，由 pump 层把原 batch 交给文件 sink 实现；测试覆盖。
- [运行中改上限不追溯] → 规范明确创建/重建时定型；在配置变更/重载场景文档说明，
  避免用户误以为热生效。
- [移除 `log_buffer_lines` 破坏既有配置与 API 消费者] → 定向错误/迁移提示 + README
  更新；不尝试自动换算。

## Migration Plan

1. 配置：把 `[daemon] log_buffer_lines = N` 改为 `[daemon] log_buffer_size = "2MB"`
   （或期望预算，可另在 `[program.<名>.log]` 设 `buffer_size`）；旧键会报错并提示
   新键，无自动换算。
2. API/前端消费者：`daemon.log_buffer_lines` → `daemon.log_buffer_bytes`；新增
   程序级 `log_buffer_bytes` 按需读取。
3. 回退：回滚代码与配置键即可；不涉及持久化数据迁移或协议兼容层。

## Open Questions

无。
