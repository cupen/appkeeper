## 1. 前置与投影

- [x] 1.1 前置核对：本变更与 `unify-name-desc`（尚未动工，后于本变更合入）没有改写同一条规范条文；验证：两份变更 `specs/` 下的 `### Requirement` 标题交集为空，`cargo test -p appkeeper` 与 webui 三连在基线上为绿
- [x] 1.2 `ProgramInfo` 新增 `actions`（`name` / `command` / `timeout`，按名排序）与四个退出字段 `last_exit_code`、`last_exit_signal`、`last_exit_duration_secs`、`last_exit_error`，均为缺省可空的增量字段，`last_exit` 不动；验证：新增单测断言各字段出现在 `/v1/status` 与 `/v1/programs` 的 JSON 中，既有投影测试全绿
- [x] 1.3 `ManagedProgram` 在观察到退出时记录信号编号与当次运行时长，运行尝试未能产生子进程（沙箱准备失败、spawn 失败）时记录失败原因并在下一次退出时清空；验证：单测覆盖 正常退出、信号终止、尚未退出、启动失败 四种取值
- [x] 1.4 WS：仅动作清单变化时也推送该程序；验证：单测构造前后两份只有 `actions` 不同的投影，断言该程序进入增量帧

## 2. Web 动作端点

- [x] 2.1 新增 `POST /api/programs/{name}/actions/{action}`，复用 `/v1` 的动作执行函数；验证：集成测试断言结果结构与 `/v1` 同构（程序、动作、退出码、耗时、是否超时、输出尾部）
- [x] 2.2 错误语义与鉴权：未知程序或动作 404、动作已在运行 409、未持会话 401；验证：集成测试逐项断言，且 401 时动作未执行
- [x] 2.3 与既有 `/api/programs/{name}/{action}` 不冲突；验证：集成测试断言 `POST /api/programs/<程序>/stop` 与新路由各走各的处理器

## 3. 前端数据与状态

- [x] 3.1 `types.ts` 与 `store.ts`：类型加上 `actions` 与四个退出字段；`store` 增加动作调用（结果、运行态、409 提示）与结果列表；验证：`pnpm exec tsc --noEmit` 通过，vitest 覆盖 成功、失败、超时、409、网络错误 五种结果
- [x] 3.2 结果面板组件：渲染 `程序.动作`、退出结果、耗时与输出尾部（等宽、可复制），逐项关闭；验证：vitest 断言成功 / 失败 / 超时三种呈现与关闭行为
- [x] 3.3 面板挂到应用外壳层，跨路由保留；验证：vitest 切换路由后面板仍在

## 4. 入口与确认

- [x] 4.1 操作菜单：内置动词之后以分隔线列出自定义动作（按名排序、中性色、`data-kind="action"` 与 `data-action`），过渡态也提供；验证：vitest 断言声明两个动作的程序菜单项顺序与属性，且 stopping 状态下仍列出
- [x] 4.2 自定义动作的内联确认：显示动作名与命令，确认才提交，取消 / Esc / 浮层外点击不执行；验证：vitest 断言确认前无请求、确认后恰一次请求、取消后零请求
- [x] 4.3 忙碌态：运行中菜单项与详情页按钮禁用并显示忙碌，409 给一行提示；验证：vitest 断言运行中再次触发不发出第二个请求
- [x] 4.4 详情页「自定义动作」区：列出名称、命令、超时，点击进入同一确认步骤；未声明时不渲染；验证：vitest 断言有 / 无动作两种渲染，点击后浮层处于确认步骤
- [x] 4.5 行尾 `⋯` 改为常驻弱化、悬停 / 聚焦加强；验证：vitest 断言默认态按钮可见（不再是零不透明度），悬停不改变列宽

## 5. 视觉规整

- [x] 5.1 字号阶梯：`xs 12 / sm 13 / md 14 / lg 16 / xl 18 / 2xl 24px`，控件高度 32px；表头不再全大写并改用中文标签（保留 PID、CPU）；验证：`pnpm exec tsc --noEmit && pnpm test && pnpm build` 通过，`pnpm dev` 下在 1440 / 1024 / 820 与明暗两套主题下截图对照（截图不入库）
  - 落地：`styles/tokens.css` 六个字号改为绝对 px（不再受根字号漂移影响）+ `--ak-control-h: 32px`；`styles/app.css` 正文 `--ak-fs-md`；表头/指标标签改 `--ak-fs-sm` + `--ak-text-dim` 且移除 `text-transform: uppercase` 与 letter-spacing；表头文案「程序 应用 状态 重启 运行时长 CPU 内存 输出/秒 错误/秒」，顶栏「运行时长」。
  - 真实浏览器核对（1440/1024/820 × 明暗）：页标题 24px、表头 13px、行高 49px、控件高 32px。
- [x] 5.2 对比度：次要文字两套主题下均达 4.5:1，状态原因文字升为次要文字；验证：以对比度计算核对令牌值（明暗各一组），结果记录在本任务下
  - 算法：WCAG 2.x 相对亮度与 `(L1+0.05)/(L2+0.05)`，`src/styles/contrast.test.ts` 直接解析 `tokens.css` 逐组合断言（五面：bg / surface / surface-2 / surface-3 / well）。
  - 暗色 `--ak-text-dim` #939db1：bg 7.17 / surface 6.76 / surface-2 6.32 / surface-3 5.70 / well 7.08；`--ak-text-faint` #8791a4：6.16 / 5.81 / 5.43 / 4.90 / 6.08。
  - 亮色 `--ak-text-dim` #4a5468：bg 6.99 / surface 7.61 / surface-2 6.80 / surface-3 6.32 / well 7.15；`--ak-text-faint` #5a6578：5.40 / 5.89 / 5.26 / 4.89 / 5.53。
  - 最弱组合为 surface-3 上的 faint（暗 4.90 / 亮 4.89），均过 4.5:1；状态原因文字改为 `.status .note` 的 `--ak-text-dim` / `--ak-fs-sm`。
- [x] 5.3 取消整行状态底色：fatal 保留行首细标记与徽章，其余只留徽章；App 概况汇总提示条降噪；行高一致；验证：既有状态徽章测试全绿，新增断言行元素不再带状态底色类名
- [x] 5.4 控件同源：复选框换成主题同色的实现，日志流标签页对齐，内层滚动条套用页面滚动条样式；验证：`pnpm test` 全绿并截图核对
- [x] 5.5 顶栏在 820 宽下指标值不被截断（按既有断点折行）；验证：在 820px 视口下断言概况条无省略号截断、刷新频率控件可见

## 6. 端到端、文档与收尾

- [x] 6.1 xtask e2e 浏览器段：声明一个写文件并以退出码 3 结束的动作，经菜单确认执行，断言结果面板显示失败与退出码、文件已写入；再经详情页的动作区执行一个成功动作；验证：`cargo run -p xtask -- e2e` 通过
- [x] 6.2 文档：README 的 Web 控制台一节与 AGENTS.md 中 `src/web.rs`、`webui/` 的说明补上「自定义动作入口」与「投影携带 actions」；验证：文档描述与实现一致
- [x] 6.3 回归：`cargo test --workspace` 与 `cargo run -p xtask -- e2e` 全绿，既有 `/api` 端点行为不变；验证：命令输出
- [x] 6.4 `openspec validate refine-webui-visual-actions --strict` 通过，实现与 delta 规范逐条对齐，无未实现的 SHALL；验证：校验输出与人工对账记录
