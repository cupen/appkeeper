## Context

动机见 proposal.md「Why」。与本设计相关的现状（均为沙箱实测，1440×900 与 390×800）：

- `program-detail.ts` 的 `:host` 为 `flex: 1; min-height: 0; overflow-y: auto; display: flex; flex-direction: column; gap: var(--ak-space-3)`。`.metrics` 带 `overflow: hidden`——在 flex 列里 `overflow` 非 `visible` 的项自动最小尺寸为 0，于是它是唯一可被收缩的项；`ak-log-viewer { flex: 1 1 auto; min-height: 260px }` 以内容为基准。日志有内容时（日志内部 `.scroller` 内容高 1947px），`.metrics` 被压到 25px、条目内容 60px 被裁，而 host `scrollH == clientH`（页面不滚动）。
- 按 D1 注入后的实测：`.metrics` 62px（条目不裁）、日志 416px、host `scrollH = clientH = 814`（无需纵向滚动）、日志内部 `.scroller` `clientH 373 < scrollH 1947`（继续自滚）。1440×700 时 host 出现纵向滚动（660 > 614），来源是日志 `min-height: 260px`。
- `overview-bar.ts` 的 `@media (max-width: 719.98px)` 中 `grid-template-areas` 首行 `'config'` 一格、其余两格 → 整条声明非法被浏览器丢弃，回落到基态三列（computed areas `"config uptime monitor" "cpu mem refresh"`，列宽 55 / 168 / 93px）：配置项 55px 被截断、系统 CPU 项 `scrollWidth 90 > clientWidth 55` 溢出。补齐首行后实测为两列、配置项 332px、无溢出。
- 日志查看器工具栏现有 stdout/stderr 标签、「跟随」复选框、配色 select 与行数 meta，没有手动刷新控件。
- 版本位 `.version:hover { color: var(--ak-text-dim) }`（比常态更暗），无指针样式，title 写「双击查看版本详情」但视觉上不像可交互控件。
- `program-table.ts` 的 `.row-actions { opacity: .45 }` 使亮色主题下 ⋯ 约 2.7:1；`styles/contrast.test.ts` 只解析 `tokens.css` 断言文字 token ≥4.5:1，不覆盖图标/控件。

## Goals / Non-Goals

**Goals:**

- 两处布局缺陷按既有规范恢复，并把「指标条不被压缩」「窄屏指标完整」写成可验收条文。
- 补齐规范已要求的日志手动刷新手段，清掉过时文案与占位符。
- 把图标/控件的非文字对比度固化为规范与测试，弱化态不再靠透明度。
- 零后端改动：投影、端点、WS 帧、配置键全部不变。

**Non-Goals:**

- 不改总览表结构与 APP 列、不加主题切换入口、不统一确认弹窗、不做窄屏侧栏折叠（见 `webui-navigation-density-and-theme`）。
- 不做日志 ANSI 渲染、搜索、复制/下载与时间戳（见 `webui-resilience-and-log-reading`）。
- 不改 ⋯ 的常驻/弱化交互语义（「列表行快捷操作」不变），不改版本位的双击语义。

## Decisions

### D1 详情页：非日志子元素退出收缩，日志以 `flex: 1 1 0` 吃剩余高度

- 写法：`:host > *:not(ak-log-viewer) { flex: 0 0 auto; }` 与 `:host > ak-log-viewer { flex: 1 1 0; }`，保留日志的 `min-height: 260px`。
- 理由：`.metrics` 的 `overflow: hidden` 让它成为唯一可收缩项；把「谁收缩」显式写死后，后续新增的信息块默认不参与收缩。`flex-basis: 0` 让日志不按内容高度撑开。
- **specificity 陷阱**：`:host > *` 是 (0,1,0)，会压过 `ak-log-viewer` 的 (0,0,1)。必须用 `:host > ak-log-viewer` 或 `:not()` 提权，否则日志被撑到内容高度（误注入实测 1190px）。
- 备选被否决：只给 `.metrics` 加 `flex: 0 0 auto`（`.notice`、致命提示、上次退出等后加的块会重蹈覆辙）；去掉 `.metrics` 的 `overflow: hidden`（圆角裁切失效，条目溢出面板）。

### D2 概况条窄屏：补齐 `grid-template-areas` 首行

- 首行改为 `'config config'`，使每行单元格数与 `grid-template-columns` 一致；顺带核对 899.98 / 640 断点是否也有 ragged areas，有则同修。
- 备选被否决：窄屏改成单列堆叠（信息密度掉太多，规范只要求「折行且不截断」）。

### D3 手动刷新：前端重取 tail，不新增端点

- 复用现有日志订阅/尾取通道（暂停跟随时重放当前 tail），工具栏加「刷新」按钮；跟随开启时该控件不产生额外请求。
- 备选被否决：新增 REST 端点（本变更零后端改动，且现有通道已能取 tail）。

### D4 版本位：保留双击，只补 affordance

- 规范「品牌位版本号与关于对话框」明写双击 + Enter/Space；改单击需 MODIFIED 且破坏既有场景，本轮不动语义。
- affordance：`cursor: pointer`、悬停/聚焦时提亮（不再变暗）并给出底色或下划线，title 与可访问名称写明「双击查看版本详情」。

### D5 ⋯ 弱化态：颜色取值替代 opacity

- 弱化态取满足 3:1 的 dim 色（如 `--ak-text-dim`），悬停/聚焦切到 `--ak-text`；不再设置 `opacity`。
- `contrast.test.ts` 增加非文字对比度断言：按 WCAG 2.x 相对亮度计算图标/控件前景与各表面底色的组合，断言 ≥3:1；组件测试断言 `.row-actions` 不再带 `opacity < 1`。

### D6 文案与占位符

- 侧栏空态改为 `ak compose <目录>` / `ak run -- <命令>`，与总览空态一致。
- 散装程序标题行的应用段改为纯文本「散装程序」，不引入新的导航语义。

## Risks / Trade-offs

- [矮视口出现页面纵向滚动] → 日志 `min-height: 260px` 在 700px 高视口下让 host 滚动（实测 660 > 614）。接受：规范只要求 900px 下无需滚动；如需更紧凑可后续下调 min-height，不改规格。
- [窄屏概况条变高] → 修复后 390px 下概况条由 78px 升到 163px（两列五行）。这是「不截断」的必然代价；若要压缩可后续合并「巡检」到配置行，不改规格。
- [非文字对比度断言与既有弱化设计冲突] → 若某处弱化态确实低于 3:1，本变更一并调整其取值；不在本轮放宽阈值。
- [specificity 写法影响后续新增块] → 已在 D1 记录；新增信息块默认不收缩是期望行为。

## Migration Plan

纯前端：`pnpm exec tsc --noEmit && pnpm test && pnpm build` → `cargo build`（重新嵌入 `dist/`）。无数据与接口迁移；回滚 = revert 前端提交并重新构建。

## Open Questions

- 日志查看器 `min-height` 是否从 260px 下调（影响矮视口是否出现页面滚动）：可在实施时按实测决定，不影响本变更的规格条文。
