## Context

动机见 proposal.md「Why」。与本设计相关的现状：

- 两条横幅在 `views/dashboard.ts`：`transport === 'poll'` → `.banner[data-mode="poll"] role="status"`「实时连接已断开 — 正以轮询方式刷新（数据可能略有延迟）」；`transport === 'offline'` → `.banner[data-mode="offline"] role="alert"`「后端不可达 — 显示的是最后已知数据（已过期）；恢复后将自动更新」。`app-shell.ts` 只渲染 `ak-overview-bar` + `.outlet`，横幅不在外壳，因此进程详情与 App 概况断线时没有任何提示（实测：这两个路由的 shadow root 内无 `.banner`）。
- `log-viewer.ts` 的 `paint()` 用 `row.textContent = e.text` 渲染每行，守护保留的 ANSI 转义被当作普通字符显示（`ak log` 同样能看到 `^[[32m`）。`MAX_ENTRIES = 5000`、`MAX_RENDER_FPS_MS = 100`；`.meta` 文案为 `N 行 · 缓冲上限 5000 行`。
- 日志来源：`store.subscribeLogs(program, stream)` → 服务端先重放环形缓冲 tail 再跟随；`resubscribe()` 已存在（`fix-webui-detail-and-bar-layout` 的手动刷新复用它）。WS 日志帧为 `{program, stream, text}` 原始 UTF-8（见 `webui-api`「数据格式」「WS 日志批量推送与背压」）。
- 守护侧：`DaemonInfo`（`src/server.rs`）由单一构造函数 `daemon_info()` 生成，`status_doc()` 同时服务 `/v1/status`、`/api/overview`（`src/web.rs`）与 WS 快照；`daemon.log_buffer_lines` 缺省 1000（`src/config.rs`），当前未进投影。前端 `lib/types.ts` 的 `DaemonInfo` 是它的镜像（含 `build: BuildInfo`）。

## Goals / Non-Goals

**Goals:**

- 降级提示在所有路由一致可见、只有一条、路由切换不丢。
- 日志可读（ANSI 着色）、可搜（缓冲内）、可带走（复制纯文本 / 下载原始字节）。
- 缓冲上限说明如实反映生效上限。
- 后端只增加一个只读投影字段，三处同源。

**Non-Goals:**

- 不做日志时间戳（需改日志帧契约，另开变更）。
- 不在守护侧剥离 ANSI（会改 `log-management`「输出捕获」语义与 `ak log` 行为）。
- 不做日志文件全文检索与跨程序搜索。
- 不改客户端 `MAX_ENTRIES`（仍是「高速日志降级显示」的有界缓冲防线）。
- 不清理未使用的 `dompurify` / `marked` / `highlight.js`；不引入任何 HTML 注入路径。

## Decisions

### D1 横幅提升到外壳

- 在 `app-shell.ts` 的 `main` 内、`ak-overview-bar` 之后、`.outlet` 之前渲染两条横幅（保留既有 `role` 与文案），并从 `dashboard.ts` 移除本地渲染。
- 理由：规范「后端不可达降级」「状态实时刷新」是控制台级要求，外壳是唯一覆盖全部路由的位置。
- 不与 `overview-bar` 的 pending / flash / apply 结果条合并：语义与生命周期不同（横幅随 transport 变化，pending 随配置差异）。
- 备选被否决：每个视图各自渲染（重复且易漏）；把横幅塞进 `overview-bar`（把「守护概况条」与「连接状态」混在一个组件）。

### D2 ANSI：纯函数解析 + 受控 DOM，不走 innerHTML

- 新增 `lib/ansi.ts`：`parseAnsi(line) → Segment[]`（`{text, fg?, bg?, bold?}`），只解析 SGR（`CSI … m`）；非 SGR 的 CSI、OSC、不完整或超长序列原样作为文本段保留。
- 渲染：`document.createElement('span')` + `style.color` / `style.backgroundColor` / `style.fontWeight`，文本一律 `textContent`；MUST NOT innerHTML。
- 性能：解析结果按 entry 缓存，只解析新增行；`MAX_RENDER_FPS_MS = 100` 的批量节流不变。
- 可读性兜底：ANSI 前景与所选档位正文色对比不足时回退为该档正文色并保留粗体（米黄 / 纸面档尤其需要）。
- 备选被否决：守护侧剥离（改 `log-management` 语义且 `ak log` 行为变化）；用 `highlight.js` / `dompurify`（引入 HTML 注入面，与「等宽只读文本」语义不符）；整行丢弃序列（丢失颜色信息）。

### D3 搜索：只扫当前缓冲

- 过滤与高亮在 `entries` 上进行，匹配用 `<mark>` 分段（同样 `textContent`）；上一处 / 下一处滚动到对应行并保持「跟随让位于浏览」。
- 不触发后端请求，不改 `MAX_ENTRIES`。

### D4 复制 / 下载

- 复制：拼接当前缓冲的纯文本（剥离 ANSI）；下载：原始字节（保留 ANSI）的 Blob，文件名 `<程序>-<stdout|stderr>-<时间戳>.log`；界面标明「当前缓冲」。
- 备选被否决：新增端点取磁盘日志（本变更零新增端点，且与「只覆盖当前缓冲」的语义不一致）。

### D5 缓冲上限：`DaemonInfo.log_buffer_lines`

- `DaemonInfo` 新增 `log_buffer_lines`（`daemon_info()` 读 `st.config.daemon.log_buffer_lines`），`types.ts` 镜像；`.meta` 文案改为标明当前行数与生效上限，守护上限低于客户端 5000 时标明生效的是守护缓冲。

### D6 与 `fix-webui-detail-and-bar-layout` 的条文叠加

- 两个变更都 MODIFIED「日志查看」：本 delta 为超集（包含其新增的「暂停跟随时手动刷新」场景），先后归档都不丢条文；实施顺序建议先 `fix-webui-detail-and-bar-layout` 再本变更。

## Risks / Trade-offs

- [ANSI 渲染性能] → 只解析新增行并缓存；批量节流不变；超长行可只解析前若干序列。
- [ANSI 颜色与三档配色冲突] → D2 的对比度兜底；stderr 行级红色系约束不受影响（行级 class 仍生效）。
- [搜索在 5000 行缓冲下的开销] → 单次扫描可接受；跳转只滚动、不重排整表。
- [新增投影字段] → 只读、值来自既有配置；旧消费者忽略；`ak ps --out json` 与 `/v1/status` 的等价性不变（同一结构体）。
- [横幅提升改变首屏高度] → 横幅仅在 poll / offline 时出现，正常态零影响。
- [复制 / 下载只覆盖当前缓冲被误认为全量日志] → 界面明确标注；全文获取仍走 CLI 与磁盘文件。

## Migration Plan

后端加字段（向后兼容）→ 前端消费并 `pnpm build` → `cargo build` 重新嵌入。回滚 = revert；投影字段多余时旧前端忽略即可。

## Open Questions

- 是否清理未使用的 `dompurify` / `marked` / `highlight.js` 依赖：与本变更无关，可另开变更。
- ANSI 是否需要「关闭着色」开关：可后续追加，不影响本变更条文。
