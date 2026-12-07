## Context

动机见 proposal.md「Why」。与本设计相关的现状（实测）：

- 总览（`views/dashboard.ts`）每个应用渲染一张 `ak-program-table`（`.showApp=${true}`），表格为 auto 布局（`table { width: 100%; min-width: 680px }`），列宽随内容浮动：1440px 下实测 程序 98 / 应用 71 或 154 / 状态 396 / 重启 71 / 运行时长 107 / CPU 79 / 内存 101 / 输出 94 / 错误 94 / ops 68px——同一视图内两张表的列边界不对齐，状态列被长原因撑到 396px。分组标题（`heading` / `headingTitle`）已显示应用名，APP 单元格是重复信息。
- 速率窗口切换是每张表一个 select，通过 `window` 事件 `ak-rate-window` 同步；单表后收敛为标题栏一个控件。
- 窄屏（≤720px）`nav` 实测高 372px（整棵树摊开），占掉半屏；无折叠、无搜索。
- `theme.ts` 提供 `getThemeMode` / `applyThemeMode` / `setThemeMode`（`localStorage['ak:theme']`，缺省 `system`），`index.html` 有首帧预涂脚本；`setThemeMode` 全仓无人调用，注释写「Settings → Appearance」但控制台没有 Settings。
- apply（`overview-bar.ts` / `app-overview.ts`）与移除（`app-overview.ts`）用 `window.confirm`；程序操作菜单用自绘浮层内联确认（规范「MUST NOT 使用浏览器系统弹窗」只约束该菜单）。

## Goals / Non-Goals

**Goals:**

- 总览成为一张列宽一致、无冗余应用列的总表，散装程序仍是独立顶层分组。
- 状态列宽度受控，长原因不再挤压其他列。
- 窄屏导航默认折叠、可展开，且不永久遮挡内容。
- 主题切换有入口、可持久、日志档位不受影响。
- apply 与移除的确认与程序操作菜单同源（自绘浮层、键盘可达），全控制台零系统弹窗。

**Non-Goals:**

- 不改详情页「常驻按钮组」禁令、不加侧栏状态点形状区分、不做按钮文案中英混排统一、不做日志时间戳。
- 不改后端投影、端点与配置键。
- 不引入新的导航层级（仍是两层树）与应用目录卡片（规范明令禁止）。

## Decisions

### D1 总览单表：`ak-program-table` 增加 `groups` 模式

- `ak-program-table` 新增可选 `groups: { app: string; desc?: string; programs: ProgramInfo[] }[]`：存在时渲染**一张** `<table>`，每组一个 `<tbody>`，组首为分组标题行（`<th colspan>`，应用名 + 程序数，`desc` 进悬停提示）；散装程序为 `app` 为空的分组，标题「散装程序」。
- 列宽：改用 `table-layout: fixed` + `<colgroup>`（每列宽度取自一组共享 token），总览与 App 概况共用同一组列宽；`showApp` 退役（两处都不再渲染应用列）。
- 速率窗口：单表后标题栏只保留一个 select（覆盖全部分组），移除 `window` 事件同步的必要性（可保留事件以兼容旧调用，但不再是多份控件）。
- 备选被否决：保留多表只加 `table-layout: fixed`（分组标题与表头仍重复、散装分区仍需第二张表、速率控件仍多份）；用 CSS grid 重写表格（丢掉表格语义与可访问性）。

### D2 状态列上限

- 状态列设宽度上限（约 22rem），原因文字 `.note` 在列内换行并两行截断（`-webkit-line-clamp: 2`）+ `title` 保留全文。
- 与「长文本与溢出」的既有单行规则区分：名称类仍单行省略，状态原因允许列内换行/截断。

### D3 窄屏折叠

- ≤720px：侧栏收为顶部条，默认折叠（品牌 + 展开入口 + 当前选中项文本）；展开为覆盖式抽屉（不挤压主内容），Esc / 点击外部 / 选中节点后关闭。
- 宽屏保持常驻两栏；概况条与内容列不受影响——`fix-webui-detail-and-bar-layout` 的「窄屏指标完整」场景仍然成立（折叠只作用于侧栏树）。

### D4 主题入口放品牌位

- 入口放侧栏品牌位（不放版本位：版本位在 ≤720px 会被隐藏）；三档（跟随系统 / 暗 / 亮）用分段控件或循环按钮，写 `localStorage['ak:theme']` 后调用 `applyThemeMode()`。
- `index.html` 首帧预涂脚本保持不变；日志档位与状态色语义按既有规范不受影响。

### D5 确认浮层统一

- 新增共用 `ak-confirm`（复用 `ak-action-menu` 的浮层与确认态样式）：apply（全局 / App 级，标明范围与 `--restart` 状态）与移除（应用名 + 删除边界说明）改用它；Esc 取消、焦点归还触发控件；MUST NOT `window.confirm`。
- 备选被否决：保留原生弹窗（与菜单内联确认割裂、文案无法富文本、无法自动化测试）。

### D6 与另两个变更的关系

- 三个变更都改 `webui-ui`，但条文不重叠：本变更改「全局程序总览」「左侧两层导航」「App 移除控制」「pending 变更提示与 apply 操作」并新增「明暗主题切换」；`fix-webui-detail-and-bar-layout` 改「进程详情」「日志查看」并新增「图标与控件的非文字对比度」；`webui-resilience-and-log-reading` 改「状态实时刷新」「后端不可达降级」「日志查看」并新增 webui-api 条目。
- 文件级重叠：`program-table.ts`、`app-shell.ts`。建议实施顺序 `fix-webui-detail-and-bar-layout` → `webui-navigation-density-and-theme` → `webui-resilience-and-log-reading`（日志查看器最后改，避免与手动刷新控件冲突）。

## Risks / Trade-offs

- [单表分组在窄屏的横向滚动] → 表格仍在自身容器内横向滚动（既有规则），分组标题行随表滚动。
- [去掉应用列后跨分组辨识度下降] → 分组标题行常驻且不可折叠；散装分组标题固定为「散装程序」。
- [窄屏抽屉遮挡内容] → 抽屉为覆盖式且可关闭，关闭后主内容恢复可交互。
- [主题切换与日志档位 / 状态色耦合] → 规范已约束日志档位不随主题；状态色与动作色按主题重映射（既有 token）。
- [确认浮层改动 apply 与移除两条链路] → 复用同一组件与同一请求路径；e2e 覆盖取消零副作用与 409 反馈。
- [三变更并行改动同一批前端文件] → 见 D6 的实施顺序与文件级冲突点。

## Migration Plan

纯前端：`pnpm exec tsc --noEmit && pnpm test && pnpm build` → `cargo build` 重新嵌入。无数据与接口迁移；回滚 = revert 前端提交并重新构建。

## Open Questions

- 按钮文案中英混排（Apply 全部 / Apply 此应用）是否统一为中文：本变更不动，可另开变更。
- 侧栏状态点是否增加形状区分（色觉障碍友好）：本变更不动，规范现状为「着色指示点 + 可访问名称」。
