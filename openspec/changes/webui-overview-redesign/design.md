# Design

## Context

动机见 proposal.md，行为契约见 `specs/`。实现前需要知道的现状：

- `src/metrics.rs`：1 Hz 采样线程写 `MetricsTable`（每程序只留最新 `ProgramMetrics`，系统 `SystemMetrics`）；`RateCounter` 已按秒保留 `RATE_BUCKETS = 300` 个桶；`spawn_sampler` 只在守护路径启动，dev 宿主没有采样器。
- `src/api.rs`：WS 帧 = 1 字节类型 + 载荷，现有类型 `SNAPSHOT=1 / STATUS=2 / LOG=3 / HEARTBEAT=4 / ERROR=5 / LOG_GAP=6`，载荷超过 `COMPRESS_THRESHOLD = 512` 字节自动压缩。
- `src/web.rs`：每会话以 `WS_POLL = 500ms` 轮询共享状态，变化则发 STATUS 帧，连接首帧为全量快照。
- 前端：`ak-program-table` 同时支持 `groups`（总览单表分组）与 `programs`（App 概况）两种模式；行钩子为 `tr[data-program]` / `td.status ak-status-badge` / `td.ops .op-trigger`，分组为 `tbody[data-group]` + `tr.group-row`；`tokens.css` 字号六档 12/13/14/16/18/24px、状态列 `22rem`、`--ak-table-min: 1100px`；`icons.ts` 用 `innerHTML=` 绑定 SVG 路径（Lit 把它当属性写，SVG 无子节点）。
- `xtask/src/e2e.rs` 浏览器段断言「总览只有一张表」「`tbody[data-group]` ≥ 2」「9 列」「状态列 ≤ 22rem」等。

硬约束：`/v1` 投影、CLI 与 appkeeper-bench 不变；采样零干扰；改状态字段时 `/v1`、`/api`、WS 三处同源。

## Goals / Non-Goals

**Goals:**

- 指标历史经既有 WS 与一个只读 REST 端点下发，守护循环语义、采样节奏与 `/v1` 投影不变。
- 一张应用卡片组件同时服务总览与 App 概况：列宽、走势、行钩子同源，不各写一份。
- 图标、控件、密度三类改动落在令牌与少数基础组件上，视图只做组合。
- e2e 行钩子尽量不动，把改动集中到「表数量 / 分组」类断言。

**Non-Goals:**

- 不做时间范围选择、阈值线、告警、指标导出。
- 不引入图表库、图标库、字体或任何新的运行时依赖。
- 不改守护状态机与命令语义，不改 `/v1`、CLI、bench。
- 历史只在内存，不落盘；守护重启后历史为空是既定行为。

## Decisions

### D1 历史存放：每程序两条定长环 + 系统一条

- `MetricsTable` 增历史区：每程序一条资源环（`ts`、可空 CPU、可空内存）与一条日志环（`ts`、stdout 行数、stderr 行数），系统一条环（`ts`、CPU、已用、总量），容量均为 300；另加 `seq: AtomicU64`，每次采样自增。
- 备选：每点四值的单环（重启时日志值只能改写历史）；落盘到文件或 SQLite（超出范围）。
- 理由：日志环可整体清空而不动资源环，正好对应「重启后日志清零、资源保留断点」两条契约。

### D2 采样线程写点，读取只锁历史区

- 采样器在 `sample_once()` 末尾对状态快照里的每个程序名写一个点：未运行写空值，日志写本秒桶（取 `rotate()` 后的最新桶）；同时清掉不在快照里的名字，程序被移除即释放。
- `RateCounter::reset()` 清桶时自增一个 generation；采样器发现 generation 变化即清空该程序的日志环，并在资源环写一个空值点作为断点。
- 读取路径只锁历史区 mutex，不碰 `sup.state`，满足「不持状态锁跨系统调用」；采样线程 panic 时与指标字段一同清空历史。

### D3 线格式：列式数组 + 同一组 serde 结构体

- `MetricsHistoryDoc { seq, step_ms, system, programs }`，`ProgramSeries { name, ts, cpu, mem, log_ts, out, err }`：每条序列自带时间戳数组，缺失点为 null。
- REST JSON 与 WS MessagePack 用同一结构体，既有「编码同构」继续成立。
- 备选：点数组（每点一个对象，体积与解析成本更高）；把历史塞进 SNAPSHOT 帧（快照形状变化、解码面变大）。
- 体积：每程序 300 点原始约 6–9 KB；WS 帧超过 512 字节自动压缩；历史帧每连接只发一次。

### D4 WS：两个新帧类型，快照后一次历史 + 每秒样本

- `src/api.rs` 增 `METRICS_HISTORY = 7` 与 `METRICS_SAMPLE = 8`。
- 会话循环在 500ms 轮询里比较 `metrics.seq()` 与上次发送值：变化则发一个 SAMPLE 帧（每程序与系统各一个点）；连接建立发完 SNAPSHOT 后发一次 HISTORY 帧。
- 采样节奏仍由采样线程决定，web 侧不新增线程与通道；样本帧延迟不超过一个采样周期加一个轮询周期。
- 备选：采样线程向会话广播（引入跨线程通道与背压）；把历史塞进 STATUS 帧（体积不可控）。

### D5 REST：`GET /api/metrics/history`

- 与 `/api/overview` 同一会话门；可选 `program=` 只取单程序（未知返回 404）；响应 gzip。
- 轮询降级（transport 为 poll）时前端按刷新频率整份重取历史：本地回环加 gzip 足够，代价是每个 tick 一次全量。

### D6 前端历史缓存：放 store，不进 StatusDoc

- `ConsoleStore` 增 `metrics`（`seq`、系统序列、`Map<程序名, 序列>`）；HISTORY 帧整体替换，SAMPLE 帧按 `ts` 追加并裁到 300；重连由新的 HISTORY 帧自然重置。
- 显示节流（刷新频率）只作用于 `emit()` 节奏，样本入环不受影响，对应「历史粒度不受节流影响」。
- 备选：把序列挂进 `doc.programs[i]`（污染与 `/v1` 同构的投影）。

### D7 卡片结构：`ak-app-card` 包 `ak-program-table`

- 卡片 = 卡片头（应用名、说明、程序数、状态分布、可选工具槽）+ 表体。总览为每个应用渲染一张卡，散装程序一张独立卡；App 概况渲染同一张卡（工具槽放速率窗口控件）。
- `ak-program-table` 增卡片模式：不渲染自身标题栏与速率控件，列宽仍读同一组令牌；行钩子 `tr[data-program]` / `td.status ak-status-badge` / `td.ops .op-trigger` 不变。
- `tbody[data-group]` + `tr.group-row` 随单表分组退役；e2e 中「一张表 / 分组数 / 组内列对齐」类断言改为「卡片数 / 卡片顺序 / 跨卡片列对齐」。
- 总览的单一速率窗口控件放页面级（摘要条一侧），卡片不各自带控件。

### D8 列与密度

- 列：名称（自适应）、状态（上限 9rem）、重启、运行时长、CPU（值 + 走势）、内存（值 + 走势）、日志速率（out 与 err + 走势）、行尾 ⋯；`--ak-table-min` 降到约 880px，使 1280px 视口侧栏展开时全部列完整可见。
- 字号收敛为 12 / 13 / 14 / 16 / 20 五档；程序行与侧栏节点行高 28px；控件高度仍 32px。
- 走势：行内为约 96×20px 的折线加淡色面积，无历史显示占位；详情页为较大走势加四窗口小柱。

### D9 图标层

- `icons.ts` 不再用 `innerHTML=` 绑定：改用 `unsafeSVG` 指令或按路径生成子节点模板，保证 SVG 子节点真实存在。
- 补齐所需图标（折叠 / 展开、⋯、日志搜索上下、关闭、启动 / 停止 / 重启、自定义动作、复制、下载、刷新、跟随），替换全部 Unicode 字符图标；图标本身 `aria-hidden`，仅图标控件保留可访问名称。
- 单测加两条防线：渲染后图标含可见子节点；组件源码不含被禁字符。

### D10 控件层

- 自绘下拉（button + listbox，键盘与原生等价）、复选框、开关、分段控件，统一 32px、令牌取色、焦点环复用 `--ak-focus-ring`。
- 工具条改为可折行布局并给控件最小宽度；次要控件在窄宽度收入溢出菜单，禁止把标签压成首字或纵向折字。

### D11 浮层与滚动

- 操作菜单浮层挂到外壳层（不再挂在带横向滚动的容器内），以 `position: fixed` 加视口坐标定位，滚动或缩放时跟随或关闭。
- e2e 在打开菜单前后校验 `document.documentElement.scrollWidth <= clientWidth` 与滚动位置不变。

### D12 侧栏

- 节点行高 28px；宽屏提供折叠入口，折叠态持久化到 localStorage；折叠条保留品牌与当前选中项提示，展开后选中态仍在。

## Risks / Trade-offs

- [大机群的历史帧体积随程序数线性增长] → zlib 压缩、每连接只发一次、REST 可按 `program` 取单程序；批量过滤留待后续。
- [轮询降级下每个 tick 全量重取历史] → 本地回环加 gzip 可接受；远程部署出现后再加 `since=<seq>` 增量。
- [两条序列长度可能不同] → 资源环保留重启前的点、日志环清零，各自带 `ts`，前端按各自时间戳对齐，不假设等长。
- [采样线程 panic 后历史为空] → 与既有「指标降级为空」一致，前端显示占位而非零线。
- [状态列收紧到 9rem] → 原因文字列内换行或截断并保留悬停提示，上限由 e2e 锁定。
- [卡片结构改动面大] → 行钩子保留，e2e 只改「表数量 / 分组」类断言；组件单测随卡片组件重写。
- [自绘控件的可访问性风险] → 键盘与 ARIA 行为由单测锁定；若不达标，降级为「原生控件 + 外观覆盖」，只牺牲外观一致性。
- [28px 行高的点击目标] → 行内触发按钮保留不小于 24px 的命中区，由 a11y 单测锁定。

## Migration Plan

- 无数据迁移：历史只在内存，守护重启即空；前端只新增一个 localStorage 键（侧栏折叠态）。
- 发布形态：SPA 与后端同二进制嵌入，无版本错配；新增 WS 帧类型对旧客户端可忽略，`/v1` 契约不变。
- 回滚：回到上一版二进制即可；e2e 浏览器段随本次更新，回滚时需同时回滚 e2e 断言。
- 实施顺序：地基（图标 / 控件 / 密度 / 缺陷修复）→ 后端历史 → 前端走势 → 卡片与摘要条 → e2e 集成，见 tasks.md。

## Open Questions

- 轮询降级是否需要 `since=<seq>` 增量历史：只在远程部署场景才有价值，不影响本次规范与任务。
- 行内走势是否需要悬停显示精确数值与时间点：当前按「当前值 + 走势」实现，悬停提示可后续补充而不改规范。

