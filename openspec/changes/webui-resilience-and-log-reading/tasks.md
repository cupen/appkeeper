## 1. 后端投影

- [x] 1.1 `src/server.rs` 的 `DaemonInfo` 新增 `log_buffer_lines`，`daemon_info()` 取 `st.config.daemon.log_buffer_lines`；验证：单测断言 `/v1/status` 与 `/api/overview` 的 `daemon.log_buffer_lines` 为配置生效值（未配置时 1000），WS 快照与两者同构
- [x] 1.2 `webui/src/lib/types.ts` 镜像该字段；验证：`pnpm exec tsc --noEmit` 通过

## 2. 降级横幅提升到外壳

- [x] 2.1 `app-shell.ts` 在 `ak-overview-bar` 之后、`.outlet` 之前渲染 poll / offline 两条横幅（保留既有 `role` 与文案），`views/dashboard.ts` 移除本地横幅；验证：vitest 断言三种路由（`/`、`/app/:app`、`/app/:app/program/:program`）下横幅均出现且只有一条
- [x] 2.2 路由切换不丢提示、恢复后自动消失；验证：vitest 在横幅显示后切换路由断言横幅仍在且只有一条，后端恢复后断言横幅消失
- [x] 2.3 真实浏览器核对（总览 / App 概况 / 进程详情 × 断线与恢复）；验证：`cargo run -p xtask -- e2e` 浏览器段断言三路由均可见横幅

## 3. ANSI 解析与渲染

- [x] 3.1 新增 `webui/src/lib/ansi.ts` 纯函数 `parseAnsi(line)`（SGR → 前景 / 背景 / 粗体；非 SGR 的 CSI、OSC、不完整序列原样保留）；验证：vitest 覆盖 基础色、256 色、truecolor、粗体、重置、不完整序列、非 SGR 序列、超长行
- [x] 3.2 `log-viewer.ts` 改用受控 DOM 渲染（`createElement('span')` + `style.*` + `textContent`），按 entry 缓存解析结果，不使用 innerHTML；验证：vitest 断言渲染后行内不出现 `^[[`、`\e[` 等可见转义字符，且含 `<script>` 的日志行不产生元素
- [x] 3.3 对比度兜底：ANSI 前景与所选档位正文色对比不足时回退为该档正文色并保留粗体；验证：vitest 在米黄 / 纸面档下断言低对比前景被回退
- [x] 3.4 三档配色下 stderr 行级红色系与既有行为不回归；验证：既有日志查看器测试全绿

## 4. 搜索

- [x] 4.1 工具栏新增搜索框：输入关键字后高亮全部匹配（`<mark>` 分段、`textContent`），提供上一处 / 下一处跳转；验证：vitest 断言匹配数、跳转顺序与目标行、搜索期间零后端请求
- [x] 4.2 搜索不打断浏览；验证：vitest 断言搜索与跳转不把视口拉回底部（跟随让位于浏览）

## 5. 复制与下载

- [x] 5.1 复制当前缓冲为纯文本（剥离 ANSI）；验证：vitest 断言复制内容不含 `\e[` / `^[[`
- [x] 5.2 下载当前缓冲为原始字节（保留 ANSI），文件名含程序、流与时间戳；验证：vitest 断言 Blob 内容保留转义序列，界面标明「当前缓冲」

## 6. 缓冲上限标注

- [x] 6.1 `.meta` 文案改为标明当前行数与生效上限，守护上限低于查看器保留上限时标明生效的是守护缓冲；验证：vitest 断言 1000 / 5000 组合下的文案，投影缺失时回退为查看器自身上限

## 7. 验收

- [x] 7.1 前端三连 + 重新嵌入：`pnpm exec tsc --noEmit && pnpm test && pnpm build` 后 `cargo build`；验证：命令全绿（31 个测试文件 / 286 个用例通过；vitest 与 7.3 沙箱均无 console error）
- [x] 7.2 全量回归：`cargo test --workspace` 与 `cargo run -p xtask -- e2e`；验证：全绿（`test result: ok` × 8 组；`ACCEPTANCE E2E PASSED (237.6s)`，浏览器段含三路由横幅与新增日志 ANSI / 无可见转义 / 搜索跳转 / 复制 / 下载断言，见 `M. browser log reading` 的 7 条 `ok:`）
- [x] 7.3 真实日志核对：用一个输出 ANSI 颜色的程序在沙箱验证着色、无可见转义字符、搜索与下载；验证：断言结果记录在本任务下（截图不入库）
  - 沙箱：`/tmp/ak-relayC-73`，独立 `daemon.toml` / socket `/tmp/ak-relayC-73/ak.sock` / webui `127.0.0.1:57795`；程序 `ansi-a` 每 200ms `printf '\033[32mGREEN\033[0m sandbox line\n'` 并输出 stderr 行。未触碰用户守护进程（pid 765）；结束已停止沙箱守护进程，确认端口 57795 无监听、无 `ansi-a` 子进程（临时目录保留，无进程 / 端口残留）。
  - 核对脚本 `/tmp/spec-go/relayC-7.3/log-reading-check.mjs`（无头 chromium，走 `?token=` 引导），结果：
    - 着色：`\e[32m` 渲染为绿 `rgb(13, 188, 121)`；
    - 无可见转义：`.scroller` 文本不含 ESC 与 `^[`，正文 `GREEN sandbox line` 完整；
    - 缓冲上限：`.meta` 为 `33 行 · 生效上限 1000 行（守护缓冲）`；
    - 搜索：`GREEN` 命中 33 处并全部 `<mark>`，下一处跳转命中可见行并显示 `1/33`；
    - 复制：剪贴板为纯文本，不含 ANSI 控制序列；
    - 下载：文件名 `ansi-a-stdout-20261208-044347.log`，内容保留 `\e[32mGREEN\e[0m` 原始字节；
    - 界面标注：`.buffer-note` 显示「仅当前缓冲」；控制台加载无 console error / 未捕获异常。
