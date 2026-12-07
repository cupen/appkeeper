## Why

两个「看得见但说不清」的问题。其一，降级提示（轮询回退 / 后端不可达）只在总览路由渲染：用户停在进程详情或 App 概况时断线，界面毫无提示，而规范「后端不可达降级」是控制台级要求。其二，日志查看器把 ANSI 转义序列原样显示成 `^[[32m` 这样的可见字符，日志可读性直接受损；同时缺少搜索与复制/下载手段，排障时只能盯着屏幕手抄。工具栏的「缓冲上限 5000 行」与守护 `log_buffer_lines`（缺省 1000）不符，是会误导用户的说明。

## What Changes

- **降级横幅提升到外壳层**：`poll`（实时连接已断开）与 `offline`（后端不可达）两条横幅由应用外壳在所有路由共享渲染，同一时刻只出现一条，路由切换不丢失、不重复；总览不再各自渲染。
- **日志 ANSI 渲染**：查看器解析 SGR 序列（前景/背景色、粗体等受支持属性）为受控样式，MUST NOT 把转义序列显示为可见字符；不受支持的序列原样保留；渲染路径 MUST NOT 注入未转义的日志文本（不走 innerHTML）。
- **日志搜索**：当前缓冲内的关键字搜索，匹配高亮 + 上一处 / 下一处跳转；只作用于已加载缓冲，不触发额外后端请求，不打断当前浏览位置。
- **复制与下载**：复制当前缓冲为纯文本（不含 ANSI 控制序列）；下载当前缓冲为原始字节（保留 ANSI 控制序列）；两者都在界面上标明只覆盖当前缓冲。
- **缓冲上限标注**：守护概况新增 `log_buffer_lines`（`/v1/status`、`/api/overview`、`/ws` 三处同源），工具栏标明当前行数与生效上限；守护上限低于查看器保留上限时标明生效的是守护缓冲。
- **不在范围**：日志时间戳（需改日志帧契约，另开变更）、ANSI 的守护侧剥离、日志文件全文检索、跨程序搜索、清理未使用的 `dompurify` / `marked` / `highlight.js` 依赖。

## Capabilities

### New Capabilities

（无）

### Modified Capabilities

- `webui-ui`：修改「状态实时刷新」「后端不可达降级」（提示由外壳在所有路由共享呈现、同一时刻只有一条）；修改「日志查看」（ANSI 渲染、搜索、复制/下载、缓冲上限标注）。该 delta 的「日志查看」条文是 `fix-webui-detail-and-bar-layout` 版本的超集（含其新增的「暂停跟随时手动刷新」场景），两者先后归档都不丢条文。
- `webui-api`：新增「守护概况携带日志缓冲上限」（`daemon.log_buffer_lines` 三处同源）。

## Impact

- **后端**：`src/server.rs`（`DaemonInfo` 新增 `log_buffer_lines` 字段与 `daemon_info()` 构造）；`src/config.rs` 不改（读既有 `daemon.log_buffer_lines`）。`/v1/status`、`/api/overview`、WS 快照共用 `status_doc()`，天然同源；`ak ps --out json` 与 `/v1/status` 的等价性不受影响（同一结构体）。
- **前端**：`app-shell.ts`（横幅提升）、`views/dashboard.ts`（移除本地横幅）、`components/log-viewer.ts`（ANSI 解析与渲染、搜索、复制/下载、meta 文案）、`lib/types.ts`（`DaemonInfo` 镜像字段）、新增 `lib/ansi.ts`（纯函数解析器）。
- **依赖**：不新增。`dompurify` / `marked` / `highlight.js` 仍不使用——本变更的 ANSI 渲染不走 HTML 注入路径。
- **测试**：Rust（`daemon.log_buffer_lines` 出现在 `/v1/status`、`/api/overview` 与 WS 快照）；vitest（ANSI 解析纯函数、渲染后不出现转义字符、搜索高亮与跳转、复制无转义 / 下载保留转义、三种路由下横幅均出现且只有一条、meta 文案）。
- **兼容性**：投影只新增字段，旧消费者可安全忽略；横幅位置变化不涉及接口与配置。
