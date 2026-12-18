# Tasks

## 1. 字号梯与品牌位排版

- [x] 1.1 `webui/src/styles/tokens.css` 新增 `--ak-fs-2xs: 11px`（紧挨 `--ak-fs-xs`），并把
  `webui/src/styles/typography.test.ts` 的「恰好五档」改为「恰好六档 11/12/13/14/16/20」、保留
  「18px / 24px 已退役」断言；验证 `cd webui && pnpm test` 通过且 `grep -c -- --ak-fs-2xs` 只在
  tokens 与品牌位样式处命中
- [x] 1.2 更新 `AGENTS.md` 的视觉约定句（字号档位 11/12/13/14/16/20px），验证
  `grep -n "11/12/13/14/16/20" AGENTS.md` 命中且不再出现「五档」描述
- [x] 1.3 品牌位重排：`.brand` 改 `align-items: flex-start`，标记 28px → 34px，新增 `.brand-text`
  纵向列（应用名 + DEV 徽章在上、版本号在下），删掉版本号的 `margin-left: calc(...)` 计算式，
  版本号取 `--ak-fs-2xs`、行高 1.2、与名字间距 2px；在 `webui/src/app-shell.test.ts` 断言品牌位
  含 `.brand-text` 且版本号位于名字列内（结构断言，不写死像素偏移），验证 `pnpm test` 通过

## 2. 信息弹窗

- [x] 2.1 `webui/src/components/version-dialog.ts` 改名为 `info-dialog.ts`，自定义元素改
  `ak-info-dialog`、关闭事件改 `ak-info-closed`，保留原生 dialog 的模态/回退 `open` 属性、焦点
  进关闭按钮、Esc 与关闭按钮两条关闭路径、`unknown` 原样与离线提示；测试文件同步改名并验证
  `cd webui && pnpm exec tsc --noEmit && pnpm test` 通过
- [x] 2.2 弹窗结构改为三段：构建（版本/git 提交/构建时间/目标平台/Rust 版本）、运行（控制端点/
  配置来源/运行时长/应用与程序数）、外观；配置来源以 `overflow-wrap: anywhere` 完整换行显示并带
  `data-field="config"` 钩子，长路径不被截断；补 `info-dialog.test.ts` 用例断言三段齐全与完整路径
  文本，验证 `pnpm test` 通过
- [x] 2.3 外观段承载三档主题控件（`.theme-btn[data-mode]`），弹窗自持 `themeMode`，切换只走
  `theme.ts` 的 `setThemeMode` / `getThemeMode`；单测断言点击后 `localStorage['ak:theme']` 变更、
  `aria-pressed` 与 `<html>` 的 `wa-dark` 类同步，且离线占位态下外观段仍可操作，验证 `pnpm test` 通过
- [x] 2.4 运行段之外不得出现版本号/配置来源的空字段：`daemon=null` 时只渲染离线提示与外观段，
  不渲染伪造的 `dt/dd`；在 `info-dialog.test.ts` 断言 `section` 与 `dd` 数量，验证 `pnpm test` 通过

## 3. 入口接线与概况条收敛

- [x] 3.1 `webui/src/app-shell.ts` 在应用名右侧加信息图标按钮（`.info-btn`，`icon('about')`、
  `aria-label`、`aria-haspopup="dialog"`、28px 命中区），与版本号双击共用 `openInfoDialog()` 与单一
  `infoOpen` 状态；删除 `.theme-switch` / `.theme-btn` 样式、`themeMode` 状态与 `selectTheme`；
  在 `app-shell.test.ts` 断言两个入口打开同一个 `ak-info-dialog`、关闭后焦点回到触发元素、弹窗
  不重复挂载，验证 `pnpm test` 通过
- [x] 3.2 折叠态（56px 轨道）与窄屏（≤720px）顶部条都渲染 `.info-btn`：折叠态隐藏应用名与版本号、
  图标与标记纵向居中，窄屏隐藏版本号但保留图标；在 `app-shell.test.ts` 覆盖三种布局分支断言
  `.info-btn` 存在且带可访问名称，验证 `pnpm test` 通过
- [x] 3.3 `webui/src/components/overview-bar.ts` 删除 `item config`（含省略号规则与 `title` 提示），
  `.bar` 的 `grid-template-areas` 按 D6 改五格三档断点；`overview-bar.test.ts` 断言条内只有运行
  时长、巡检、系统 CPU、系统内存与刷新这五项、不出现配置来源路径，验证 `pnpm test` 通过
- [x] 3.4 补无障碍与对比度断言：`components/a11y.test.ts` 断言新增图标按钮有可访问名称、源码不含
  被禁 Unicode 字符图标；`styles/contrast.test.ts` 断言品牌位版本号取 `--ak-text-dim` 且两套主题
  下不低于 4.5:1，验证 `pnpm test` 通过

## 4. 端到端与集成验收

- [x] 4.1 更新 `xtask/src/e2e.rs` 浏览器段：概况条期望改五项（390px 段删 `item config`）、品牌
  断言增加标记 34px 与版本号在小号档、`ak-version-dialog` 选择器全改 `ak-info-dialog`、主题三档
  改为「先开信息弹窗再点 `.theme-btn`」并在 320px 与折叠态各跑一次、离线占位段沿用；验证
  `cargo run -p xtask -- e2e` 通过
- [x] 4.2 前端三连与嵌入：`cd webui && pnpm exec tsc --noEmit && pnpm test && pnpm build` 后
  `cargo build --release` 成功，二进制内嵌新前端
- [x] 4.3 回归确认后端未受影响：`cargo test --workspace` 通过，`/v1` 投影、CLI 与 bench 行为不变
- [x] 4.4 真实浏览器人工复核（1280px 侧栏展开与折叠、1440px、320/390px、暗 / 亮主题）：品牌位
  读作一块、信息弹窗三段完整、配置来源完整可读、主题切换在折叠态与窄屏可达；发现的问题已修复或
  回填为任务

## Workflow follow-up

- 归档前用 `openspec validate --specs` 确认正式规范无损合入，再执行 `openspec archive webui-brand-info-popup --yes`。
- 归档后核对 `openspec/specs/` 下 webui-ui 与 webui-visual-system 的修改条目已合入（含品牌位信息
  弹窗、主题入口位置、概况条五格与六档字号梯）。
