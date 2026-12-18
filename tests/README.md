# appkeeper 全量验收（tests/）

一条命令跑全三层：单测 → 构建 → 集成 → e2e。

```bash
python3 tests/run.py                     # 全量（默认 docker/podman，无引擎则本机降级）
python3 tests/run.py --stages unit,build # 子集
python3 tests/run.py --build-image --region cn
python3 tests/run.py --engine host       # 强制本机执行（降级，报告中标注）
```

退出码即结论：0 = 通过；1 = 不通过。报告落在 `tests/reports/<run>/report.md`，
各层原始输出在同目录 `logs/`，`tests/.run/last-run.json` 记录最近一次结论。

## 分层与门禁

| 层 | 内容 | 门禁 |
|---|---|---|
| 单测 | `cargo test --workspace --lib --bins`（容器内 `--test-threads=8`）；`webui`: `tsc --noEmit` + `pnpm test` | 失败不中断（一次看全问题） |
| 构建 | `cargo build --release`（build.rs 内嵌 webui 产物）+ 产物 `ak --version` 冒烟 | 失败**断路**，后续层记为未执行 |
| 集成 | `cargo test --workspace --tests`（`foreground_dev.rs`、`revamp_integration.rs`，真进程真 socket） | 失败不中断 |
| e2e | `cargo run -p xtask -- e2e`（CLI 旅程 + Playwright 真实浏览器 + dev 控制台 DC1–DC12）+ bench firehose 10s | 失败不中断 |

环境健康门禁在层执行前跑：镜像内 cargo/node/pnpm/chromium 可用、`/work` `/out`
可写；不健康则硬停、各层记失败，不进入后续层。

## 环境边界与隔离

- 环境派生自仓库既有的验收镜像 `docker/Dockerfile.test`（debian:bookworm-slim，
  rustup/node/pnpm/playwright chromium 版本钉死在 ARG），构建入口同
  `scripts/docker-test.sh`；`tests/env/` 只放派生说明，不复制 Dockerfile（防漂移）。
- 隔离：每次运行独立容器（`--name tests-appkeeper-<run>-<层>`），项目命名空间
  `tests-appkeeper`；`target/` 由仓库派生的命名卷遮罩，绝不复用宿主产物（宿主
  glibc 差异会造出假绿灯）；不发布端口（e2e 在容器内 localhost 随机端口/临时
  socket 路径收尾自清）；不注入宿主环境变量，仅传 `HOST_UID/HOST_GID` 供收尾
  归还挂载目录属主。
- 容器内以 root 跑（生产验收镜像的既定形态）并统一 `umask 000`：e2e 的
  identity 场景要降权到 `nobody` 写 `/tmp` 工作区文件，默认 `022` 的目录权限
  会让该分支误报；`umask 000` 只作用于本次运行的临时工作区。
- 单测并发上限 `--test-threads=8`：24 核默认并行会让定时等待型用例（shutdown
  响应顺序、compose ensure-running）互相挤压出假红；8 线程连续多轮稳定，断言不变。
- 不需要 compose：appkeeper 是 CLI + 守护进程，e2e 自起自停 daemon。
- 降级：无 docker/podman 时本机执行同一脚本，报告中标注「未容器化」并降低
  同构结论权重。

## 覆盖清单（能力 → 用例）

单测/集成覆盖所有模块的单元行为；下表聚焦旅程级（e2e）覆盖，`xtask/src/e2e.rs`
里的 pass 函数是本轮验收的用例本体。

| 能力 | 旅程用例 |
|---|---|
| background-daemon / process-management / process-sandbox | `offline_pass` `boot_sim_pass` `state_dir_pass` `detach_pass` `stop_signal_pass` `sandbox_pass` `sandbox_linux_pass` |
| control-plane / tcp-control-endpoint | `tcp_control_endpoint_pass` `identity_pass` `cli_pass` |
| app-registry / apply-workflow | `scaffold_pass` `compose_up_pass` `config_pass` `remove_guard_pass` |
| foreground-run（`ak dev`） | `foreground_dev_pass` `dev_console_pass`（DC1–DC12） |
| actions | `actions_offline_pass` `actions_online_pass`（含 dev 动作） |
| log-management | `browser_log_pass` + `src/pump.rs` 单测 |
| configuration | `config_pass` + `src/config.rs` 单测 |
| webui-api / webui-ui / webui-build / webui-visual-system | `webui_pass` `browser_pass` `browser_layout_pass` + `webui/src/**/*.test.ts` |
| benchmark / bench-webui-integration | `bench_pass` `bench_webui_pass` + firehose 10s |
| metrics | `src/metrics.rs` 单测 + `/v1/status` 投影断言 |
| service-registration | `systemd_smoke_pass`（Linux；Windows 段在 CI 覆盖） |
| release-pipeline / ansible-deployment / docker-test-env | **缺口**：发布 workflow / ansible 不在本轮运行时验收内，由 CI 与发布流程覆盖 |

新功能进清单才算了账：加能力时同步补 e2e 用例并更新本表。

## 与 test-all skill 的偏离

- e2e 用例本体住 `xtask/src/e2e.rs`（栈内既有设施，含 Playwright 浏览器段），
  不另建 `tests/e2e/` 双份套件；`tests/e2e/README.md` 为台账指针。
- 环境由既有验收镜像派生，未新建 compose；`tests/env/README.md` 记录派生关系。

## 验收发现与已知缺口（2026-12-10 首轮）

- **已修**：守护形态的 `startsecs = 0.0` 原先按「先判退出」处理，一过性命令（首个 tick
  前已退出）会被判启动失败并进入重试/FATAL；现与 dev 宿对齐为「spawned is started」，
  先晋级再判退出（`src/program.rs`，回归测试 `zero_startsecs_promotes_before_observing_an_exit`）。
  同一竞态曾让并行单测的 `landlock_nested_*` / `sandbox_handle_*` 偶发 Fatal。
- **按 spec 保留**：`ak run -- <短命命令>` 仍报「startsecs 内退出并判定启动失败」——
  ad-hoc 注册的启动判定（默认 `startsecs = 3.0`）是 control-plane 明确契约，不是缺陷；
  一过性命令请用 `ak dev` 或直接前台执行。
- 环境已修：镜像补 `procps`（e2e 的 `pid_alive`/`signal_pid` 需要可执行 `kill`）；
  容器与 `docker-test.sh` 统一 `umask 000`（root 下 identity 降权写 `/tmp` 工作区）；
  单测 `state_dir_set_get_delete_roundtrip` 补 root 文档默认形态断言。
