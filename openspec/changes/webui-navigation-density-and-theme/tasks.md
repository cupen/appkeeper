## 1. 总览单表与列宽

- [x] 1.1 `program-table.ts` 新增 `groups` 模式：一张 `<table>`、每组一个 `<tbody>` + 分组标题行（应用名 + 程序数，`desc` 进悬停提示；散装分组标题为「散装程序」），`showApp` 退役、两处都不再渲染应用列；验证：vitest 断言总览渲染为单表、分组标题行数量与应用数一致、表内不出现「应用」表头
- [x] 1.2 固定列宽：`table-layout: fixed` + `<colgroup>` 共享列宽 token，总览与 App 概况共用同一组列宽；验证：vitest 断言两处同名列宽度一致，e2e 在 1440px 断言各分组同名列的 x 坐标一致
- [x] 1.3 速率窗口收敛为标题栏单一控件并覆盖全部分组；验证：vitest 断言切换后全部分组的速率列立即按新窗口显示
- [x] 1.4 `dashboard.ts` 改为传 `groups`（含散装分组），fatal / backoff 组内优先排序保持不变；验证：vitest 断言排序与既有行为一致、点击行仍进入对应详情

## 2. 状态列上限

- [x] 2.1 状态列设宽度上限，原因文字在列内换行 + 两行截断并以 `title` 保留全文；验证：vitest 断言长原因下状态列宽度不超过上限且其余列宽度不变，e2e 在 1440px 断言状态列不超上限
- [x] 2.2 名称类单行省略的既有规则不回归；验证：既有长名称相关测试全绿

## 3. 窄屏导航折叠

- [x] 3.1 ≤720px 侧栏收为顶部条并默认折叠（品牌 + 展开入口 + 当前选中项），展开为覆盖式抽屉，Esc / 点击外部 / 选中节点后关闭；验证：vitest 断言默认折叠、展开后列出全部 app 与程序（含散装）、关闭后主内容恢复可交互
- [x] 3.2 折叠态当前选中项可辨识、展开入口键盘可达；验证：vitest 断言展开入口可聚焦并经 Enter 展开，折叠态显示当前选中项
- [x] 3.3 宽屏两栏不回归，概况条与内容列不受折叠影响；验证：e2e 在 1440px 断言侧栏常驻，在 390px 断言主内容占满宽度、无横向滚动且概况条指标完整（与 `fix-webui-detail-and-bar-layout` 的窄屏场景一致）

## 4. 主题切换

- [x] 4.1 品牌位新增主题切换入口（跟随系统 / 暗 / 亮），写 `localStorage['ak:theme']` 并调用 `applyThemeMode()`，切换即时生效；验证：vitest 断言三档切换后 `<html>` 的 `wa-dark` 类与持久化值正确、刷新后保持
- [x] 4.2 日志配色档位不受主题影响；验证：vitest 断言切换主题后日志区档位样式不变
- [x] 4.3 入口在窄屏同样可见、可键盘操作并带可访问名称；验证：vitest 断言 390px 下入口存在且可聚焦触发

## 5. 确认浮层统一

- [x] 5.1 新增共用 `ak-confirm`（复用 `ak-action-menu` 的浮层与确认态样式），支持 Esc 取消、焦点归还与确认 / 取消按钮；验证：vitest 断言 Esc 与取消不产生请求、焦点回到触发控件
- [x] 5.2 全局 apply 与 App 级 apply 改用 `ak-confirm`（标明范围与 `--restart` 状态）并移除 `window.confirm`；验证：vitest 断言零 `window.confirm` 调用、确认后恰一次请求、取消零请求
- [x] 5.3 移除应用改用 `ak-confirm`（应用名 + 删除边界说明 + 不自动停止存活程序）并移除 `window.confirm`；验证：vitest 断言文案要点、409 反馈与成功后导航行为不变
- [x] 5.4 全仓无残留系统弹窗；验证：`grep -rn "window.confirm\|window.alert\|window.prompt" webui/src` 无命中

## 6. 验收

- [x] 6.1 前端三连 + 重新嵌入：`pnpm exec tsc --noEmit && pnpm test && pnpm build` 后 `cargo build`；验证：命令全绿，控制台加载无 console error
- [x] 6.2 全量回归：`cargo test --workspace` 与 `cargo run -p xtask -- e2e`；验证：全绿，浏览器段含 1440 / 390 下的总览、主题切换与移除确认断言
- [x] 6.3 真实浏览器核对（1440 与 390、明暗两套主题）：单表列边界、状态列宽度、窄屏折叠与展开、主题三档；验证：断言结果记录在本任务下（截图不入库）

  真实浏览器（playwright/chromium，`cargo run -p xtask -- e2e` 的浏览器段）实测断言：
  - 1440 总览单表：`tableCount = 1`，3 个分组（alpha / acts / 散装）的 9 列左边界逐列一致（±1px），行与表头对齐；状态列宽 308px（= `--ak-col-status` 22rem 在 14px 根字号下的解析值），未超上限。
  - 2.1 长原因：向状态单元格注入长原因后，9 列表头宽度全部不变（±1px），原因在列内换行截断。
  - 3.3 1440 两栏：侧栏 220px、`position: sticky` 常驻，内容列紧贴侧栏，`.nav-toggle` / `.nav-scrim` 计算样式为 `display: none`。
  - 3.3 390 窄屏：主内容宽度 = 视口宽度，`documentElement.scrollWidth ≤ clientWidth`（无横向滚动），概况条 5 个指标值均完整（无截断、无溢出）。
  - 窄屏折叠/展开：默认 `data-nav-open=false`；展开后遮罩 + 抽屉列出全部 app/程序；Esc 关闭并归还焦点到 `.nav-toggle`；点遮罩关闭；选中节点后关闭且主内容恢复交互（点击行可跳转详情）。
  - 主题三档：暗 / 亮即时切换 `wa-dark` 类并写入 `localStorage['ak:theme']`，刷新后保持「亮」；日志区 `data-log-palette` 与日志表面颜色在主题切换前后不变。
  - 移除确认浮层：取消与 Esc 均零请求且焦点回到「移除应用」；确认后对 `/api/apps/beta/remove` 恰一次请求，409 反馈与成功后导航行为不变；apply 确认前零请求、确认后对 `/api/apply` 恰一次请求。
