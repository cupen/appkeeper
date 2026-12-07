## 1. 详情页信息流

- [x] 1.1 `program-detail.ts` 按 design D1 分配 flex：`:host > *:not(ak-log-viewer) { flex: 0 0 auto; }` 与 `:host > ak-log-viewer { flex: 1 1 0; }`（保留日志 `min-height: 260px`）；验证：vitest 断言有日志输出时 `.metrics` 的 `scrollHeight <= clientHeight`（条目不被裁），且 `ak-log-viewer` 高度等于 host 剩余高度
- [x] 1.2 散装程序标题行的应用段改为「散装程序」，不再渲染 `-` 占位符；验证：vitest 断言散装程序详情标题行不含 `-` 占位符、应用段文本为「散装程序」，应用内程序标题行不变
- [x] 1.3 真实浏览器几何核对（1440×900 与 1440×700）：指标条高度、host 是否纵向滚动、日志内部 `.scroller` 是否继续自滚；验证：`cargo run -p xtask -- e2e` 浏览器段新增断言——1440×900 下 host `scrollHeight == clientHeight` 且 `.metrics` 条目无裁切

## 2. 概况条窄屏断点

- [x] 2.1 `overview-bar.ts` 窄屏 `grid-template-areas` 首行补齐为 `'config config'`，并核对 899.98 / 640 断点不存在 ragged areas；验证：vitest 断言 390px 下概况条使用两列五行布局，配置项与系统 CPU 项无横向溢出
- [x] 2.2 390×800 真实浏览器核对：概况条各项 `scrollWidth <= clientWidth`、指标值无省略号截断；验证：e2e 浏览器段在 390px 视口断言上述两项

## 3. 日志手动刷新

- [x] 3.1 `log-viewer.ts` 工具栏新增「刷新」控件：暂停跟随时重取该流当前 tail 并刷新视图，跟随保持关闭、用户浏览位置不被拉回底部；验证：vitest 断言点击后恰发出一次重取、视图内容更新、跟随仍为关闭、滚动位置不变
- [x] 3.2 跟随开启时该控件不产生额外请求；验证：vitest 断言跟随时触发不发出重取请求

## 4. 文案与可发现性

- [x] 4.1 `console-tree.ts` 空态文案改为 `ak compose <目录>` / `ak run -- <命令>`（与总览空态一致）；验证：vitest 断言空态文本不含 `ak add`
- [x] 4.2 版本位 affordance：`cursor: pointer`、悬停/聚焦时提亮（不再变暗）并给出底色或下划线，title 与可访问名称写明「双击查看版本详情」；双击与 Enter/Space 语义不变；验证：vitest 断言可访问名称与 title 文本、双击仍打开对话框、键盘 Enter 仍可打开

## 5. 非文字对比度

- [x] 5.1 `program-table.ts` 行尾 ⋯ 弱化态改为颜色取值（dim 色），移除 `.row-actions { opacity: .45 }`；验证：vitest 断言 `.row-actions` 的 `opacity` 为 1，悬停/聚焦切换到更强前景色
- [x] 5.2 `styles/contrast.test.ts` 增加非文字对比度断言：按 WCAG 2.x 相对亮度计算图标/控件前景与各表面底色的组合，明暗两套主题均 ≥3:1；验证：`pnpm test` 全绿，并在本任务下记录实测最弱组合数值
  - 实测（`pnpm test` → `styles/contrast.test.ts`）：弱化态 `--ak-text-dim` 对五种表面最弱为 dark `--ak-surface-3` 5.70:1 / light `--ak-surface-3` 6.32:1；行尾 ⋯ 默认 dim 对 `--ak-surface-2` 为 dark 6.32:1 / light 6.80:1；全前景集最弱组合 light `--ak-accent` / `--ak-surface-3` 5.12:1。两套主题均 ≥3:1。

## 6. 验收

- [x] 6.1 前端三连 + 重新嵌入：`pnpm exec tsc --noEmit && pnpm test && pnpm build` 后 `cargo build`；验证：命令全绿，启动后控制台加载无 console error
- [x] 6.2 全量回归：`cargo test --workspace` 与 `cargo run -p xtask -- e2e`；验证：全绿，浏览器段包含本变更新增的 1440×900 与 390×800 几何断言
  - 实测：`cargo test --workspace` 780 passed / 0 failed；`cargo run -p xtask -- e2e` → `ACCEPTANCE E2E PASSED (237.3s)`，1288 项断言 0 失败，`BROWSER PASS OK` / `BROWSER LAYOUT PASS OK` / `BROWSER LOG READING PASS OK`，无残留临时 workspace。
