# Design

## Context

现状（`webui/src`）：

- `app-shell.ts` 的品牌位是三段散装内容：`.brand`（28px `ak` 标记 + 16px 应用名 + DEV 徽章）、
  与标记左边缘对齐的 `.version`（12px，双击打开 `ak-version-dialog`）、再下面一条三档
  `.theme-switch`。三者各占一行，靠 `margin-left: calc(space-2 + 28px + space-3)` 对齐到名字列。
- `overview-bar.ts` 的 `.bar` 是六格显式 grid，其中 `item config` 承载守护配置来源路径，
  是唯一允许省略号的格子。
- 字号梯由三处共同锁定：`styles/tokens.css`（`--ak-fs-xs..xl`）、`styles/typography.test.ts`
  （断言「恰好五档 12/13/14/16/20」）、`AGENTS.md` 的视觉约定句。
- 投影数据齐备：`DaemonInfo` 已含 `version`、`build`、`socket`、`config_source`、`uptime_secs`、
  `apps`、`monitor_interval`、`system`（`lib/types.ts`），`/api/overview` 与 WS 快照同源。
- 约束：视觉取值只走令牌；图标一律内联 SVG；控件自绘；对比度与字号有测试锁下限；外壳与品牌位
  在 `ak-app` 的 shadow DOM 内，e2e 经 `ak-app`.shadowRoot 取选择器。

## Goals / Non-Goals

**Goals:**

- 低频元信息（配置来源、构建、运行时长、主题）收进一个入口、一个弹窗，弹窗内可读全文。
- 品牌位读作一块：标记更大，应用名与版本号成组、间距收紧。
- 主题入口在宽屏常驻、折叠态与窄屏顶部条都可达。
- 字号梯把新增的 11px 档写成令牌与测试，不留 ad-hoc 数值。

**Non-Goals:**

- 不改后端、`/v1` 投影、CLI 与 bench；不做配置编辑（弹窗只读展示）。
- 不新增路由或「设置页」，不引入前端依赖。
- 不改变日志配色档位、状态色/动作色语义与刷新频率语义。

## Decisions

### D1 把「关于」对话框升格为 `ak-info-dialog`

`components/version-dialog.ts` 改名为 `components/info-dialog.ts`，自定义元素 `ak-info-dialog`，
关闭事件 `ak-info-closed`；内容按三段组织：构建 → 运行 → 外观，`formatBuiltAt` 与 `unknown`
原样显示、离线只显示提示的既有行为保留。

- 备选：保留 `ak-version-dialog` 标签只往里面加内容。否决——标签与「关于」语义都会误导后来者，
  而改名成本只有 1 个测试文件、`app-shell.ts` 与 5 处 e2e 选择器。

### D2 两个入口共用一个弹窗、一份状态

`.brand` 内的信息图标按钮（`.info-btn`，图标 `about`）与 `.version` 双击都调用同一个
`openInfoDialog()`；shell 只保留一个 `infoOpen` 布尔状态，MUST NOT 出现第二套并行的元信息界面。

- 备选：版本位改成跳到设置路由。否决——为一个只读信息面板引入路由与页面不成比例。

### D3 品牌位重排为「标记 + 文字列」

`.brand` 的 `align-items` 由 `center` 改 `flex-start`；标记 28px → 34px（内字仍取 `--ak-fs-md`，
不与应用名争主次）；新增 `.brand-text` 纵向列：第一行应用名 + DEV 徽章，第二行版本号。版本号的
`margin-left` 计算式删除，改为列内自然左对齐 + 2px 上间距 + `--ak-fs-2xs`，行高 1.2。名字因此
比现状上移约 3–4px，版本号紧贴名字。

- 备选：给名字加 `margin-top` 负偏移。否决——写死像素位移，标记再调整就错位；顶对齐 + 列内间距
  才是结构性的。

### D4 字号梯新增 11px 档并显式化

`tokens.css` 增 `--ak-fs-2xs: 11px`；`typography.test.ts` 由「恰好五档」改为「恰好六档
11/12/13/14/16/20」，并保留「18px / 24px 已退役」的断言；`AGENTS.md` 的档位句同步为六档。
11px 只允许出现在品牌位版本号这类元信息。

- 备选：用 12px 配更暗取色冒充「更小」（用户已否决）；或直接写 `font-size: 11px`。否决——绕过
  令牌，之后没人知道 11px 是授权档位。

### D5 主题切换迁入弹窗「外观」段

状态与持久化仍只走 `theme.ts`（`getThemeMode` / `setThemeMode` / `applyThemeMode`）；
`ak-info-dialog` 自持 `themeMode` 并渲染三档分段控件（`.theme-btn[data-mode]` 钩子沿用）；
`app-shell` 侧删掉 `themeMode` 状态、`selectTheme` 与 `.theme-switch` 样式与模板。

- 备选：shell 持状态、把值下传。否决——弹窗是唯一宿主，跨层同步是白付的复杂度。

### D6 概况条去 `config` 单元

`.bar` 的 `grid-template-areas` 六格改五格：≥1120px 一行 `uptime monitor cpu mem refresh`；
720–1119px 两行（`uptime monitor` / `cpu mem refresh`）；≤720px 两列四行。`item config` 的
省略号与 `title` 提示一并删除，配置来源只在弹窗里以 `overflow-wrap: anywhere` 完整换行显示。

- 备选：留在条里改成图标 + tooltip。否决——路径靠悬停读不合理，弹窗里还能选中复制。

### D7 断点与折叠态的可见性

窄屏（≤720px）顶部条与宽屏折叠轨道（56px）都渲染 `.info-btn`（28px 行高命中区、
`aria-label` 说明用途）；折叠态与窄屏隐藏应用名与版本号——版本号仍在弹窗「构建」段可见，
不丢信息。

- 备选：折叠态一并隐藏图标。否决——主题入口会在折叠后消失，违反「任何断点可达」。

### D8 选择器契约与 e2e 钩子

保留 `.version`、`.brand .mark`、`.brand-block`（e2e 与离线探测依赖）；新增 `.info-btn` 与
`ak-info-dialog`；删除 shell 层的 `.theme-switch`；`.theme-btn[data-mode]` 改在弹窗 shadow root
内出现，e2e 先打开弹窗再点击。

## Risks / Trade-offs

- [e2e 断言面广] → 同一次改动内同步 `xtask/src/e2e.rs` 的 `ak-version-dialog` 选择器、主题点击
  路径与概况条 `item config` 期望，并跑 `cargo run -p xtask -- e2e`。
- [11px 文本可读性] → 版本号沿用 `--ak-text-dim`（两套主题均满足 4.5:1），11px 只用于非关键路径
  元信息；`styles/contrast.test.ts` 增一条锁住版本号取色，避免将来换成低对比度颜色。
- [弹窗成为唯一主题入口] → 单测覆盖折叠态与窄屏分支都渲染 `.info-btn`，e2e 在 320px 与折叠态
  各点一次三档切换。
- [品牌块几何回归] → 上移靠 `flex-start` + 列内 2px，不写死像素偏移；单测断言结构与可访问名称，
  几何量测放在 e2e。

## Migration Plan

- 无数据迁移：`localStorage` 键 `ak:theme` 与 `index.html` 的首帧预绘逻辑不变，用户既有主题
  选择保留。
- 回滚：纯前端，`git revert` 单个提交即可；后端契约未变。
