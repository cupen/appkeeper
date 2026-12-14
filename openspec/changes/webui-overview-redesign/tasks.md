# Tasks

## 1. 视觉地基：令牌、图标与控件

- [x] 1.1 收敛 `webui/src/styles/tokens.css`：字号档位改为 12 / 13 / 14 / 16 / 20 五档，新增程序行与侧栏节点行高令牌（28px），状态列上限收到 9rem，`--ak-table-min` 降到约 880px；同步改 `styles/typography.test.ts` 断言五档字号、28px 行高与 32px 控件高，验证 `cd webui && pnpm exec tsc --noEmit && pnpm test` 通过
- [x] 1.2 修复 `webui/src/components/icons.ts` 的 SVG 绑定（不再用 `innerHTML=`，改为真实子节点模板或 `unsafeSVG`），并把 `components/icons.test.ts` 的形状断言从「比较绑定数据」改为「渲染后 SVG 含可见图形子节点」；验证 `pnpm test` 通过且各生命周期 slug 的图形子节点非空
- [x] 1.3 补齐图标集并替换全部 Unicode 字符图标（侧栏折叠箭头、行尾 ⋯、动作菜单、日志搜索上下、关闭、复制 / 下载 / 刷新 / 跟随），仅图标控件保留可访问名称；新增单测扫描 `components/` 与 `views/` 源码不含被禁字符，验证 `pnpm test`（含 `components/a11y.test.ts`）通过
- [x] 1.4 实现控制台外观的下拉、复选框、开关与分段控件（32px、令牌取色、焦点环复用 `--ak-focus-ring`、键盘与 ARIA 与原生等价），替换日志工具条、概况条与表格标题栏中的原生控件；补控件单测覆盖键盘操作、可访问名称与选中状态，验证 `pnpm test` 通过
- [x] 1.5 更新 `AGENTS.md` 中 webui 视觉取值描述（字号档位与行高），验证 `grep -n "12/13/14/16/20" AGENTS.md` 命中且不再出现 18/24px 的描述

## 2. 缺陷修复：工具条、浮层与侧栏

- [x] 2.1 日志工具条在 1280px 下不再折字：可折行布局加控件最小宽度，窄宽度把次要控件收入溢出菜单；更新 `components/log-viewer.test.ts` 与 e2e `browser_log_pass` 的工具条断言，验证 1280px 下每个控件标签单行完整（`scrollWidth <= clientWidth`）且按钮高度仍为 32px
- [x] 2.2 操作菜单浮层移出滚动容器（挂到外壳层、fixed 视口定位），打开菜单与确认步骤不改变页面滚动位置、不产生横向滚动；更新 `components/action-menu.test.ts` 与 e2e `browser_pass` 断言，验证打开前后 `document.documentElement.scrollWidth <= clientWidth` 且滚动位置不变
- [x] 2.3 侧栏树改紧凑行（28px）并提供宽屏折叠入口，折叠态持久化到 localStorage、折叠条保留当前选中项；更新 `components/console-tree.test.ts` 与 `app-shell.test.ts`，验证折叠后内容列变宽且页面无横向滚动、刷新后保持折叠、展开后选中态仍在
- [x] 2.4 跑通受第 1、2 组影响的 e2e 浏览器段（图标节点、工具条、菜单位移、侧栏折叠），验证 `cargo run -p xtask -- e2e` 通过

## 3. 指标历史：守护侧与通道

- [x] 3.1 在 `src/metrics.rs` 增加历史区（每程序资源环与日志环、系统环，各 300 点，另加 `seq` 计数）与只读读取；采样器每 tick 写点、按 `RateCounter` 的重启信号清空日志环并在资源环写空值断点、清理已移除程序；补单测覆盖长度有界、移除释放、重启语义、空值不填充、采样线程 panic 后历史为空，验证 `cargo test -p appkeeper metrics::` 通过
- [x] 3.2 在 `src/api.rs` 增加 `METRICS_HISTORY` 与 `METRICS_SAMPLE` 帧类型与列式序列结构体（REST JSON 与 WS MessagePack 同源），补帧往返单测，验证 `cargo test -p appkeeper api::` 通过
- [x] 3.3 在 `src/web.rs` 接入历史：连接建立发完快照后发一次历史帧、`seq` 变化时发采样帧，新增 `GET /api/metrics/history`（会话门、`program` 过滤、未知程序 404、gzip），dev 宿主返回 200 空序列且不推历史帧与采样帧；补 WS 与端点测试，验证 `cargo test -p appkeeper web::` 通过且 `/v1` 投影相关测试不变
- [x] 3.4 前端接入历史：`lib/types.ts` 增帧常量与序列类型、`lib/frames.ts` 解码、`lib/store.ts` 缓存（历史帧整体替换、采样帧按 `ts` 追加并裁到 300、轮询降级重取端点、显示节流不影响入环）；补 `lib/frames.test.ts` 与 `lib/store.test.ts` 用例，验证 `cd webui && pnpm exec tsc --noEmit && pnpm test` 通过

## 4. 指标可视化：走势、面板与摘要

- [x] 4.1 新增走势组件（行内 sparkline 与详情页大走势：无历史占位、空值断点、随主题取色）与四窗口速率小柱；补组件单测覆盖空历史、全空值与重启断点，验证 `pnpm test` 通过
- [x] 4.2 进程详情指标条改为指标面板（当前值 + 5 分钟走势 + 四窗口小柱），保持面板不被压缩、日志占满剩余高度；更新 `views/program-detail.test.ts`，验证 `pnpm test` 通过
- [x] 4.3 概况条接入系统 CPU / 内存的 5 分钟走势，并新建健康摘要条组件（状态计数覆盖散装程序、待应用数、系统走势；本组只建组件与单测，接入总览页面属于 5.2 / 5.3）；更新 `components/overview-bar.test.ts`，验证无历史时显示占位而非零线
- [x] 4.4 更新并跑通受第 3、4 组影响的 e2e 浏览器段（详情面板、走势占位、刷新频率不影响历史粒度、历史端点与帧），验证 `cargo run -p xtask -- e2e` 通过

## 5. 总览重做：摘要条与应用卡片

- [ ] 5.1 新增 `ak-app-card`（卡片头：应用名、说明、程序数、状态分布、可选工具槽；表体复用 `ak-program-table` 的卡片模式，不渲染表头工具条），行钩子保持 `tr[data-program]` / `td.status ak-status-badge` / `td.ops .op-trigger`；新增卡片单测并调整 `components/program-table.test.ts`（去掉 `tbody[data-group]` 依赖），验证 `pnpm test` 通过
- [ ] 5.2 把第 4 组建好的健康摘要条组件接入总览顶部（状态计数、待应用数、系统 CPU / 内存及走势）；补单测覆盖散装程序计数、异常计数与无历史占位，验证 `pnpm test` 通过
- [ ] 5.3 总览改为「摘要条 + 每应用一张卡片 + 散装卡片」，页面级单一速率窗口控件，卡片与行排序规则不变；更新 `views/dashboard.test.ts`，验证卡片数、卡片顺序、行顺序与单一速率控件符合规范
- [ ] 5.4 App 概况复用同一张卡片（卡片头承载速率窗口，页面标题区保留 apply 与移除应用）；更新 `views/app-overview-remove.test.ts`，验证两路由同名列的列边界一致且移除流程不受影响
- [ ] 5.5 更新 e2e 浏览器段：把「一张表 / `tbody[data-group]` ≥ 2 / 9 列 / 状态列 ≤ 22rem」改为「卡片数与顺序 / 跨卡片列对齐 / 新列数 / 状态列 ≤ 9rem / 1280px 侧栏展开时全部列可见」，验证 `cargo run -p xtask -- e2e` 通过

## 6. 集成验收

- [ ] 6.1 全量后端测试通过：`cargo test --workspace`
- [ ] 6.2 前端三连与嵌入：`cd webui && pnpm exec tsc --noEmit && pnpm test && pnpm build` 之后 `cargo build --release` 成功，二进制内嵌新前端
- [ ] 6.3 端到端与基准冒烟：`cargo run -p xtask -- e2e`（含浏览器段）与 `cargo run -p appkeeper-bench -- --case firehose --duration 10` 通过，`/v1` 投影、CLI 与 bench 行为不变
- [ ] 6.4 真实浏览器人工复核（1280px 侧栏展开、1440px、暗 / 亮主题）：卡片与摘要条、走势、图标、控件、日志工具条、菜单不位移；验证复核清单各项通过，发现的问题已修复或回填为任务

## Workflow follow-up

- 归档前用 `openspec validate --specs` 确认正式规范无损合入，再执行 `openspec archive webui-overview-redesign --yes`。
- 归档后核对 `openspec/specs/` 下 webui-ui、webui-visual-system、webui-api、metrics 四个规范中本次的新增与修改条目均已合入。

