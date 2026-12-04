# 容器运行时选型研究：appkeeper 的「单机 Compose 风格」编排

> 状态：研究笔记（spec-new 选型输入），不是提案、不创建 change、不改代码或正式规范。
> 第一轮调研：2026-11-22。**第二轮追加：2026-11-26（见 §11 起）**。运行时版本与 API 版本会
> 继续演进，实施前须按目标版本复核。
>
> **重要变更：用户已明确否决第一轮的「Docker Engine 为默认后端」推荐（不需要 Docker）。**
> 第二轮在「不使用 Docker」的约束下重新复核 Podman 与 containerd；§0–§10 保留作历史对比，
> 其中 Docker 默认结论不再有效。
>
> 标记约定：**[F] 官方事实**（给出官方 URL）；**[E] 本机实测**（Podman 6.2.1 rootless /
> containerd 2.4.2 / Docker 29.10.1，2026-11-26，Linux x86_64）；**[I] 推断/工程判断**；
> **[R] 推荐**。第一轮只用 [F]/[I]/[R]，第二轮新增 [E]。

## 0. 结论速览

> **第一轮结论（已被用户否决，保留作历史）**：以下「Docker Engine 为默认后端」的推荐不再
> 有效；第二轮在「不需要 Docker」前提下的结论见 §11 与 §15。

**[R] 首选集成面不是某个运行时的私有协议，而是 Docker 兼容的 Engine REST API（HTTP/1.1，Unix socket / Windows 命名管道）。**

- 默认后端：**Docker Engine**（跨 Linux/Windows 的 API 最稳定、版本协商最明确、容器/镜像/网络/卷/日志/健康/事件覆盖最完整）。
- Linux 上的兼容后端：**Podman 的 Docker-compatible API**（rootless/daemonless 优先，接口与 Docker 兼容层同构）。
- **不建议直接选 runc**：它只消费 OCI bundle，不提供镜像、网络、卷、日志轮转、健康检查、常驻 API；直接采用等于 appkeeper 自己造容器引擎。
- **不建议直接选 containerd**：它是给编排器嵌入的 gRPC/Go 引擎，没有 Compose/CLI 体验；Rust 侧要自行维护 protobuf/gRPC 绑定，收益与成本不匹配。
- **nerdctl 只适合作为 CLI 兜底适配器**，不能作为主集成面：没有自己的常驻 API，Compose 仍依赖外部实现。
- **不要为 Docker 与 Podman 写两套后端**。二者共享 Docker-compatible API，应做成「一个协议、多个 provider」+ 能力探测；也不建议做跨越 runc/containerd/Docker 的「通用 OCI 引擎抽象」，那会退化成最小公分母。
- 最大的架构问题不是选哪个运行时，而是**事实源归属**：容器 PID、退出码、stop/restart、日志、健康一旦交给运行时，appkeeper 现有 7 态进程机和 pump/日志/健康逻辑不能原样复用；必须先决定每个字段由谁拥有。

---

## 1. appkeeper 的现有事实与集成基线

### 1.1 已有能力

**[F] appkeeper 已经是「单机、应用级、Compose 风格」的原生进程编排器**：

- 应用由 `app_dir` 注册表发现，app 配置由 `[app]` + `[program.<name>]` 组成；支持 `priority`、`depends_on`（可跨应用、成环拒绝）、四档 `restart`（`no`/`on-failure`/`always`/`unless-stopped`）、`exit_codes`、指数退避、`startsecs`/`startretries`、`stop_timeout`。
  （仓库事实：`/data/workbench/repos-ai/appkeeper/src/config.rs`、`/data/workbench/repos-ai/appkeeper/openspec/specs/configuration/spec.md`、`/data/workbench/repos-ai/appkeeper/openspec/specs/process-management/spec.md`）
- 已有健康检查三型：`http(s)://`、`tcp://`、其余为 `exec` 命令行，含 `interval`/`timeout`/`retries`/`start_period`，连续失败标记 `unhealthy`，可 `restart_on_unhealthy`。
  （`/data/workbench/repos-ai/appkeeper/src/config.rs` 的 `HealthCheck`/`HealthKind` 与 `parse_health`）
- 已有 stdout/stderr 接管、环形缓冲、按 `max_size`/`keep` 轮转；日志目录与持久 `state_dir` 分离。
  （`/data/workbench/repos-ai/appkeeper/src/pump.rs`、`src/config.rs` 的 `LogOptions`、`configuration` 规范）
- 已有 7 态状态机（`stopped/starting/running/stopping/backoff/exited/fatal`），由 `std::process::Child` 的 `try_wait`/退出码驱动；Unix 用独立进程组 + `SIGTERM`→`SIGKILL`，Windows 用 Job Object（kill-on-close）兜底清理进程树。
  （`/data/workbench/repos-ai/appkeeper/src/program.rs`、`src/platform.rs`、`process-management` 规范）
- 已有控制面 HTTP/1.1 客户端与传输层：**Unix domain socket、Windows 命名管道、`tcp://` 三种形态**，HTTP 语义在 `client.rs`，形态细节封在 `transport.rs`；控制面不使用通用 HTTP 客户端，`ureq` 只给健康探测用。
  （`/data/workbench/repos-ai/appkeeper/src/client.rs`、`src/transport.rs`）
- **命名冲突**：`ak compose` 已经被占用——`ak compose up [dir]` 读取 `<dir>/.appkeeper.toml`，把一组原生程序注册并启动；`compose` 也用于 app 注册表管理。新增「容器 Compose」不能直接复用该词义。
  （`/data/workbench/repos-ai/appkeeper/README.md` 的「`ak compose up`：声明式一条命令」、`src/main.rs`）

**[I] 结论**：appkeeper 已有的编排语义（app/project、program/service、depends_on、priority、restart、health、日志、控制面、Web UI）与 Compose 的「单机多服务应用」高度同构。新增容器能力时，**真正要新增的是「容器执行后端」以及镜像/网络/卷三类资源模型**，而不是从零实现编排。

### 1.2 与容器模型的根本差异

**[F]** 当前受管对象是 appkeeper 自己 `Command::spawn` 出来的直接子进程：PID 是宿主机 PID，退出码来自 `Child::try_wait`，停止通过信号/Job Object，日志来自子进程 pipe。

**[I]** 容器不是 appkeeper 的子进程：真正的容器进程由 runc/container shim/conmon 等运行时创建，通常位于独立 PID/挂载/网络 namespace；appkeeper 即使以 `podman run` 前台方式拿到一个 CLI PID，也可能只是客户端代理，容器本体由 conmon/运行时持有。**因此「容器 PID、退出、stop、restart、logs、健康」的事实源默认在运行时，而不在 appkeeper 的 `ManagedProgram`。**

---

## 2. 候选的层级与能力

### 2.1 层级关系

```text
Compose 文件 / appkeeper TOML（声明层，非运行时）
        |
        ├── Docker Compose（参考实现；可驱动 Docker Engine）
        ├── podman compose（薄包装，转调 docker-compose 或 podman-compose）
        └── nerdctl compose（CLI，驱动 containerd）
                 |
        ┌────────┴────────┐
     Docker Engine     Podman（libpod + conmon）
        |                 |
     containerd?       OCI runtime（runc/crun 等）
        |
     containerd shim → runc/crun
        |
     OCI runtime（runc/crun）→ Linux kernel namespaces/cgroups
```

- **[F] OCI runtime（runc）是最底层**：runc 是「按 OCI 规范启动和运行容器」的 CLI，消费 OCI bundle（rootfs + `config.json`），README 明确说它是「a low level tool not designed with an end user in mind」，主要被更高层容器软件使用。
  （https://github.com/opencontainers/runc）
- **[F] OCI runtime spec 的 bundle 只描述进程、rootfs、mount、namespace、hook、cgroup 等**；网络配置和卷清理只作为 hook 的使用场景出现，不是规范自带的资源管理。
  （https://github.com/opencontainers/runtime-spec）
- **[F] containerd 是常驻 daemon（Linux 与 Windows），管理镜像传输/存储、容器执行与监督、底层存储与网络挂接**，设计目标是「embedded into a larger system」，而不是给最终用户直接用；Linux 上通过 runc 等、Windows 上通过 hcsshim 等执行。
  （https://github.com/containerd/containerd）
- **[F] Docker Engine 是 daemon + REST API**；官方 SDK 有 Go/Python，也可直接调 REST。
  （https://docs.docker.com/engine/api/）
- **[F] Podman 是 daemonless 的容器引擎**，默认以 CLI 工作；需要 API 时另起 `podman system service`（systemd socket activation，空闲退出）。
  （https://docs.podman.io/en/latest/markdown/podman.1.html、https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）
- **[F] Podman 的 `podman compose` 不是内置 Compose 引擎**，而是「a thin wrapper around an external compose provider such as docker-compose or podman-compose」，把参数转给外部工具并让它连到本地 Podman socket。
  （https://docs.podman.io/en/latest/markdown/podman-compose.1.html）
- **[F] nerdctl 是 containerd 的「Docker-compatible CLI」**，支持 `nerdctl compose`，但不是 containerd 核心项目，也不提供自己的常驻 API；构建还需要 BuildKit daemon。
  （https://github.com/containerd/nerdctl）

### 2.2 能力矩阵

| 能力 | runc | containerd | nerdctl | Docker Engine | Podman |
|---|---|---|---|---|---|
| 镜像拉取/存储 | 无（只给 rootfs） | 有：content store + snapshotter；OCI Distribution 兼容 registry | 经 containerd；构建需 BuildKit | 有：`/images/*`、registry 认证 | 有：本地 storage；Buildah 共建镜像 |
| 网络 | 无；需外部 CNI/hook | 底层网络挂接；CNI 插件需另装 | 经 containerd/CNI | 有：bridge/host/none/overlay/ipvlan/macvlan，端口发布 | 有：Netavark + aardvark-dns；rootless 默认 pasta |
| 卷 | 只有 mount 配置 | snapshot/挂载原语；无 Compose 卷模型 | 经 containerd | 有：managed volume、bind mount、volume driver | 有：`podman volume`、bind mount |
| 容器生命周期 | `create/start/run/delete`，单容器、前台 | task service：create/start/stop/delete、事件 | CLI 编排 | daemon 全生命周期 + events + restart policy | conmon 持有容器进程；`podman` CLI；API service 可选 |
| 健康检查 | 无 | 无 Docker 式 health（CRI 另有 probe） | Compose healthcheck 经 CLI | Dockerfile `HEALTHCHECK` / API `HealthConfig`，inspect 暴露健康态 | `--health-cmd` 等，`--health-on-failure`，`podman healthcheck run` |
| 日志 | 继承 stdio，自行处理 | task IO / CRI 日志；无统一轮转 | 经 containerd/CLI | 可插拔 logging driver；默认 `json-file`，默认不轮转 | `k8s-file`/`journald`/`none`/`passthrough`；默认 `journald` |
| 常驻 API | 无 | gRPC（Go client） | 无自有 API | REST，版本化、协商 | Docker-compatible REST + libpod，需另起 service |
| Windows | 不支持（Linux only） | daemon 支持 Linux/Windows（runc/hcsshim） | Linux 容器 WSL2 已知可用；Windows 容器实验性 | Linux 容器经 WSL2/Hyper-V；Windows 容器仅 all-users + Pro/Enterprise | 仅 Linux 容器；Windows/macOS 必须 VM（Windows WSL/Hyper-V；macOS libkrun/applehv） |

来源：runc/OCI（https://github.com/opencontainers/runc、https://github.com/opencontainers/runtime-spec）；containerd（https://github.com/containerd/containerd）；Docker 网络/卷/日志/重启（见 §2.3 引用）；Podman（https://docs.podman.io/en/latest/markdown/podman-run.1.html、https://docs.podman.io/en/latest/markdown/podman-network.1.html、https://docs.podman.io/en/latest/markdown/podman-volume.1.html）；nerdctl（https://github.com/containerd/nerdctl）。

### 2.3 关键能力细节（官方事实）

**镜像、网络、卷**

- **[F] Docker 网络**：默认 bridge；`host` 去掉网络隔离、`none` 完全隔离、`overlay` 面向多 daemon；自定义网络支持容器名解析；bridge 上的端口默认只在本机/同网络可达，需 `-p/--publish` 才对外；daemon 负责动态子网与 IP 分配。
  （https://docs.docker.com/engine/network/）
- **[F] Docker 卷**：volume 由 Docker 完全管理，内容存在于容器生命周期之外，可多容器同时挂载，不自动随容器删除；bind mount 依赖宿主机目录结构；volume 默认落在 `/var/lib/docker/volumes/<name>/_data`，支持 volume driver。
  （https://docs.docker.com/storage/volumes/）
- **[F] Podman 网络**：使用 Netavark 后端，aardvark-dns 提供按容器名/别名的 DNS；rootless 默认 pasta（默认不做 NAT、复制主接口 IP；接口选择可能失败）；默认 bridge `podman` 为 `10.88.0.0/16`。
  （https://docs.podman.io/en/latest/markdown/podman-network.1.html）
- **[F] Podman 卷**：`podman volume` 提供 create/inspect/ls/rm/prune/export/import/mount 等子命令；root 卷默认在 `/var/lib/containers/storage/volumes`，rootless 在 `$HOME/.local/share/containers/storage/volumes`。
  （https://docs.podman.io/en/latest/markdown/podman-volume.1.html、https://docs.podman.io/en/latest/markdown/podman.1.html）

**生命周期与重启**

- **[F] Docker restart policy**：`no`（默认）、`on-failure[:max-retries]`、`always`、`unless-stopped`。`on-failure` 在 daemon 重启后不会恢复；`always` 会在 daemon 重启后恢复（手动 stop 后仅在 daemon 重启或手动 restart 时恢复）；`unless-stopped` 连 daemon 重启也不恢复被手动 stop 的容器。策略由 daemon 执行。
  （https://docs.docker.com/engine/containers/start-containers-automatically/）
- **[F] Podman `--restart`**：`no/never`、`on-failure[:max_retries]`、`always`、`unless-stopped`；`podman stop`/`kill` 后策略不生效。**宿主机重启后的恢复依赖 `podman-restart.service`（systemd）**，不是 `--restart` 单独保证；官方还建议在 systemd unit 中直接用 systemd 的 `Restart=`。
  （https://docs.podman.io/en/latest/markdown/podman-run.1.html）
- **[I]** 这与 appkeeper 的 `restart` 字面量几乎一一对应，但**执行者不同**：Docker 由 daemon 执行，Podman 由 conmon +（重启场景）systemd 执行，appkeeper 目前由自己的状态机执行。若两边都开重启，会出现双重重启/退避竞争。

**健康与日志**

- **[F] Docker 健康**：Dockerfile `HEALTHCHECK` 在启动时检查容器健康；Engine API 文档定义 `Health`/`HealthConfig`/`HealthcheckResult` schema，并通过 `GET /containers/{id}/json`（inspect）暴露容器状态。
  （https://docs.docker.com/reference/dockerfile/、https://docs.docker.com/reference/api/engine/version/v1.57/）
- **[F] Compose 的 `depends_on` 条件**：`service_started`（只需在运行）、`service_healthy`（依赖方须由 `healthcheck` 判定健康后才启动）、`service_completed_successfully`（须成功跑完）。Compose 默认只等「running」，不等「ready」；`service_healthy` 才会等健康检查通过。
  （https://docs.docker.com/compose/how-tos/startup-order/）
- **[F] Podman 健康**：`--health-cmd`、`--health-interval`（默认 30s）、`--health-retries`（默认 3）、`--health-start-period`（默认 0s）、`--health-timeout`（默认 30s）、`--health-on-failure`（none/kill/restart/stop，默认 none）；start-period 内失败保持 `starting`，之后失败标记 `unhealthy`；`podman healthcheck run` 可手动执行，返回 0/1/125。
  （https://docs.podman.io/en/latest/markdown/podman-run.1.html、https://docs.podman.io/en/latest/markdown/podman-healthcheck-run.1.html）
- **[F] Docker 日志**：默认 `json-file`，默认不做轮转，可能写满磁盘；官方推荐 `local`（默认轮转、开销更低）；支持 `none/local/json-file/syslog/journald/gelf/fluentd/awslogs/splunk/etwlogs/gcplogs`；`max-size`/`max-file` 是创建时固定的 `log-opts`，daemon 级改动只影响之后创建的容器；`none` 下 `docker logs` 无输出。
  （https://docs.docker.com/engine/logging/configure/）
- **[F] Podman 日志**：`--log-driver` 支持 `k8s-file`（`json-file` 的别名）、`journald`、`none`、`passthrough`、`passthrough-tty`，默认 `journald`；`--log-opt` 支持 `path`、`max-size`、`max-file`、`log-rotate`、journald 的 `tag`/`label`；`passthrough` 在 remote client 与 TTY 下不可用（TIOCSTI 风险）。
  （https://docs.podman.io/en/latest/markdown/podman-run.1.html）
- **[F] Podman logs 的边界**：`podman logs` 只是批量读取「当时存在的日志」；与 `podman run` 组合不保证顺序；容器被删除时存在日志文件先被删的竞态。
  （https://docs.podman.io/en/latest/markdown/podman-logs.1.html）

**[I]** appkeeper 现有的 pump + 环形缓冲 + 自管轮转，和运行时的日志 driver/轮转是两套事实源。若把容器 stdout/stderr 接到 appkeeper pipe，会丢掉运行时日志 driver 的语义（journald、远程 driver、容器删除后的保留策略），还要处理 attach 断线重连；若改用运行时日志，appkeeper 的 `log` 配置和 Web UI 日志页必须改成「代理读取」，不能继续假设日志文件由自己写。

### 2.4 「其他方案」是否更合适

- **[F] Podman Quadlet**：官方 Podman 文档明确「To manage containers, pods, volumes, networks and images declaratively via systemd, use quadlet files」；Quadlet 把容器声明转成 systemd unit，由 systemd 负责启动、依赖和重启。
  （https://docs.podman.io/en/latest/markdown/podman.1.html）
  **[I]** Quadlet 是「Linux + systemd + Podman」场景下非常合适的单机声明式方案，尤其适合系统服务；但它把编排事实源交给 systemd，且不覆盖 Windows/macOS。若 appkeeper 愿意把产品收窄为 Linux/systemd 容器编排，Quadlet 可以作为「不自研编排层」的候选；若要保持跨平台单二进制和现有控制面，则不适合作为核心。
- **[I] Docker Compose CLI / `podman compose` 作为编排委托**：如果产品要求直接消费标准 `docker-compose.yml`，委托给 Compose provider 比自研 Compose 语义更贴近规范；代价是 appkeeper 只拥有「声明与展示」，不拥有容器/网络/卷/重启/日志的事实源。`podman compose` 本身也只是外部 provider 的薄包装。
  （https://docs.podman.io/en/latest/markdown/podman-compose.1.html、https://github.com/compose-spec/compose-spec）
- **[I] Kubernetes/k3s、Nomad 等**：面向多机/集群与调度，超出「单机 Compose 风格」；引入 CRD/调度/网络插件模型，与 appkeeper 轻量定位和 TOML 配置模型不匹配。
- **[I] LXD/Incus、systemd-nspawn**：系统容器/轻量 VM 模型，不是 OCI 镜像 + Compose 语义；镜像、网络、卷、生态与 Docker/Podman 不同，不能直接复用 Compose 工作流。
- **[R]** 若「单机 Compose 风格」的硬约束只是「一条命令拉起一组有依赖的服务」，appkeeper 现有的 `ak compose up` + 原生程序模型已经覆盖；只有当产品明确需要 **OCI 镜像、容器网络、卷、端口发布** 时，才值得引入容器运行时。这个范围判断应在 spec 里先做，而不是默认「必须先选容器引擎」。

---

## 3. Rust daemon 的合适集成面

| 方案 | 主集成面 | Rust 成本 | 适合度 |
|---|---|---|---|
| runc | OCI bundle + `runc` CLI | 自己建 rootfs、namespace、CNI、卷、日志、状态库、API | 极低（非选型） |
| containerd | gRPC（protobuf） | 需生成/维护 tonic/prost 绑定；服务多、模型重；无 Compose | 低 |
| nerdctl | CLI 文本/JSON | 解析 CLI 输出与退出码；无稳定 API；构建依赖 BuildKit | 中低（兜底） |
| Docker Engine | REST（Unix socket / npipe） | appkeeper 已有 HTTP/1.1 + Unix socket 传输基础；只需版本前缀、流式读取、错误映射 | 高 |
| Podman | Docker-compatible REST（需 `podman system service`）或 CLI | REST 与 Docker 同构；CLI 输出不可靠 | 高（Linux） |

### 3.1 Docker Engine REST

- **[F] API 是版本化的 REST**：路径形如 `/v1.57/containers/...`；不写版本前缀已废弃；不支持的版本返回 HTTP 400；官方声明 API 向后兼容，破坏性变更会显著标注；SDK 自动做版本协商，`DOCKER_API_VERSION` 可禁用协商，客户端降级是「best effort」，新特性会被关闭/响应被调整。
  （https://docs.docker.com/engine/api/、https://docs.docker.com/reference/api/engine/version/v1.57/）
- **[F] 当前文档矩阵**：Docker 29.10.0 对应 API 1.57，最低支持 1.40；1.40 以下已弃用且当前 Engine/CLI 不再支持。
  （https://docs.docker.com/engine/api/）
- **[F] 默认本地接入是 Unix socket**（示例 `unix:///var/run/docker.sock`）；要远程访问需显式 `-H tcp://...`，默认端口 2375（无 TLS）/2376（TLS）；官方明确警告：未安全化的远程访问可让非 root 用户取得宿主机 root 权限，**能访问 daemon socket 基本等于 root 控制宿主机**。
  （https://docs.docker.com/engine/daemon/remote-access/）
- **[I] 对 appkeeper 的适配**：`src/transport.rs` 已抽象 Unix socket/TCP/Windows 命名管道，`src/client.rs` 已是 HTTP/1.1 + chunked 读取；新增一个「Docker API 客户端」可以复用传输层，但要单独处理：版本前缀、`Host` 头、错误 JSON、`/containers/{id}/logs` 与 `/events` 的长连接/流式读取、`attach` 的 hijack 语义。不要为了 Docker API 把控制面客户端改成通用 HTTP 库（会破坏现有 IPC 所有权模型）。

### 3.2 Podman API

- **[F] REST 分两层**：Docker-compatible 层（官方称支持 Docker v1.40 API）+ Podman 原生 Libpod 层（pods 等特有功能）。
  （https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）
- **[F] API 文档/规范**：`podman system service` 的 API 文档入口在 `/_static/api.html`，OpenAPI 在 `/_static/swagger.yaml`；文档明确「Podman v2.x+ RESTful API」，同时包含 Docker-compatible 与 Libpod。
  （https://docs.podman.io/en/latest/_static/api.html、https://docs.podman.io/en/latest/_static/swagger.yaml）
- **[F] 版本语义比 Docker 宽松**：官方说「Both APIs are versioned, but the server does not reject requests with an unsupported version set」。
  （https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）
- **[I]** 这意味着 Podman 的「兼容」不等于 Docker 的严格版本契约：客户端不能假设所有 Docker endpoint/字段行为完全一致；必须做 capability probe（`/version`、`/info`、实际 endpoint 探测）和显式能力矩阵，而不是只按 Docker 版本号分支。官方页面没有给出稳定性/弃用承诺，spec 不应把 Podman 兼容层当作长期稳定 API 契约。

### 3.3 containerd gRPC / nerdctl CLI

- **[F] containerd 的 Go client 通过 gRPC 暴露服务**：`ContainerService`、`ImageService`、`ContentStore`、`TaskService`、`SnapshotService`、`DiffService`、`EventService`、`NamespaceService`、`LeasesService`、`HealthService`、`VersionService` 等；`client.New(address)` 连接 daemon，`IsServing` 做健康握手，API 类型来自 `github.com/containerd/containerd/api/services/...` 的 protobuf 生成代码。
  （https://pkg.go.dev/github.com/containerd/containerd/v2/client）
- **[F] containerd 只自带调试用 `ctr`**，官方 getting-started 明确 `ctr`「is solely made for debugging containerd」，更友好的 CLI 是 nerdctl；runc 与 CNI 插件要单独安装。
  （https://github.com/containerd/containerd/blob/main/docs/getting-started.md）
- **[F] nerdctl 没有自己的 API/daemon**：README 只描述它对 containerd 的 CLI 封装、Compose、rootless、BuildKit 依赖；Windows 上 Linux 容器「Known to work on WSL2」，Windows 容器「experimental support」。
  （https://github.com/containerd/nerdctl）
- **[I]** Rust 侧接 containerd 等于维护一套 gRPC/protobuf 生成物和 containerd 领域模型（content/snapshot/task/lease/namespace），远比 Docker REST 重；且没有 Compose 语义，仍要自己实现编排。除非 appkeeper 的目标是成为 Kubernetes 类平台，否则不划算。

### 3.4 runc OCI 边界

- **[F] runc 只支持 Linux**，可以直接 rootless 运行（需 user namespace，`runc spec --rootless` + 可写 `--root`）；官方建议不要直接用它，除非有特殊场景必须避开 Docker/Podman。
  （https://github.com/opencontainers/runc）
- **[F] OCI runtime spec 只定义 bundle/config**：进程、rootfs、mount、namespace、hook、Linux cgroup 资源；镜像分发、网络、卷、日志、健康、重启策略都不在 runtime 范围内。
  （https://github.com/opencontainers/runtime-spec）
- **[I]** 直接接 runc 的工程范围：镜像 pull/解包/分层、overlay/fuse-overlayfs、user namespace 映射、网络 namespace + Netavark/CNI/pasta、端口发布、卷生命周期、容器状态库、日志 driver/轮转、健康检查、重启退避、事件流、清理与 GC、Windows 路径（runc 不支持）。这基本是「自研 Docker/Podman」，与 appkeeper 轻量单二进制的定位冲突。

---

## 4. Podman 深挖：daemonless 与常驻 API 的关系

### 4.1 无 daemon 不等于无服务

- **[F] Podman 默认 daemonless**：大多数命令可由普通用户直接运行，容器进程由 conmon 等持有；不需要 Docker 式常驻 daemon。
  （https://docs.podman.io/en/latest/markdown/podman.1.html）
- **[F] 但 REST API 需要单独起服务**：`podman system service` 创建监听服务，通常由 systemd socket activation 拉起，空闲后退出；`--time` 默认 5 秒，`0` 表示不退出；也可直接指定 endpoint URI。只支持一个监听 socket。
  （https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）
- **[F] socket 路径**：rootful 默认 `unix:///run/podman/podman.sock`；rootless 默认 `unix://$XDG_RUNTIME_DIR/podman/podman.sock`（如 `/run/user/1000/podman/podman.sock`）。
  （https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）
- **[I]** 所以「选 Podman = 不需要 daemon」只对 CLI 成立；**选 Podman REST = 仍然有一个 systemd 管理的 API 服务**，只是它按需启动、空闲退出。appkeeper 若要求 `compose up` 随时可用，必须处理「服务未启动/未安装/被禁用」的失败路径，或由 appkeeper 自己拉起 `podman.socket`（这会引入对 systemd 的依赖）。

### 4.2 认证与权限边界

- **[F] API 安全依赖 Unix socket 文件权限**：「only the user running the service will be able to access it」；要绑 TCP 时应要求 TLS 客户端证书，官方强烈建议 mutual TLS；API 提供 Podman 的全部功能。
  （https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）
- **[F] rootless 容器对其他用户/root 不可见**：非 root 用户创建的容器「are not visible to other users and are not seen or managed by Podman running as root」。
  （https://docs.podman.io/en/latest/markdown/podman.1.html）
- **[I] 这直接决定 appkeeper 的部署模型**：
  - appkeeper 以 root/system service 运行 → 只能管理 rootful Podman socket（或用户显式授权），**管不到普通用户的 rootless 容器**。
  - appkeeper 以登录用户运行 → 只能管理该用户的 rootless socket；多用户/多租户需要每用户一个 appkeeper 实例。
  - 这与 appkeeper 现有「daemon 以自身 euid 运行、可 root 降权到程序 user」的身份模型不是同一维度：Podman rootless 的 user namespace 映射由 `/etc/subuid`/`/etc/subgid` 决定，appkeeper 的 `user`/`group`/`umask` 字段对容器进程不直接生效。

### 4.3 Compose 依赖外部 provider

- **[F] `podman compose` 是薄包装**：默认 provider 是 `docker-compose`（两者都装时优先）或 `podman-compose`；可通过 `compose_providers` 或 `PODMAN_COMPOSE_PROVIDER` 指定；只是把参数转发给外部工具并配置其连接本地 Podman socket。
  （https://docs.podman.io/en/latest/markdown/podman-compose.1.html）
- **[F] Compose 规范本身是厂商中立的**，Docker Compose 是参考实现，其他实现包括 Nerdctl、Podman Compose、Okteto Compose 等。
  （https://github.com/compose-spec/compose-spec）
- **[I]** 如果 appkeeper 要「读标准 `docker-compose.yml`」，最省事且最贴近规范的做法是委托 `docker compose`/`podman compose`，但这样 appkeeper 就退化为「启动器 + 状态展示」，项目/服务/资源的事实源在 Compose provider 和运行时；要自己持有事实源，就得实现 Compose 语义（至少 services/networks/volumes/depends_on/healthcheck/profiles/项目命名/孤儿清理），成本远高于接 Engine API。

### 4.4 重启、健康、日志的所有权

- **[F] Podman 的容器进程由 conmon 监督；`--restart` 在 `podman stop/kill` 后不生效；重启主机后需 `podman-restart.service` 才恢复**。
  （https://docs.podman.io/en/latest/markdown/podman-run.1.html）
- **[F] 健康检查由 Podman 按容器配置执行，`podman healthcheck run` 只做手动触发**；start-period/retries 语义与 Docker 接近但不完全同一实现。
  （https://docs.podman.io/en/latest/markdown/podman-run.1.html、https://docs.podman.io/en/latest/markdown/podman-healthcheck-run.1.html）
- **[F] 日志由运行时按 `--log-driver` 持有**，默认 journald；`passthrough` 才把标准流转发出来，且 remote/TTY 禁用。
  （https://docs.podman.io/en/latest/markdown/podman-run.1.html）

---

## 5. rootless 与平台边界

### 5.1 Linux rootful / rootless

| 维度 | Docker rootful | Docker rootless | Podman rootful | Podman rootless |
|---|---|---|---|---|
| 守护/服务 | `dockerd` 常驻，root 运行 | daemon+容器都在 user namespace，无 root 权限；user-level systemd service | 无中央 daemon；root 运行 CLI/conmon | 无中央 daemon；普通用户 CLI/conmon；自动 user namespace |
| socket | `/var/run/docker.sock`，root/组可访问 | `/run/user/<uid>/docker.sock` | `/run/podman/podman.sock` | `$XDG_RUNTIME_DIR/podman/podman.sock` |
| 身份前提 | root 或 docker 组（等价 root 权限） | `newuidmap`/`newgidmap`，`/etc/subuid`+`/etc/subgid` 至少 65536 从属 ID | root | `/etc/subuid`+`/etc/subgid`；overlayfs 旧内核需 fuse-overlayfs；NFS 等分布式 FS 不支持 |
| 网络 | bridge/端口发布完整 | 用户态网络栈 | Netavark，端口发布完整 | 默认 pasta；官方称当前创建网络设备需要 pasta |
| 可见性 | 全机 | 仅该用户 | 全机 | 仅该用户；root 的 Podman 看不到 |

来源：Docker rootless（https://docs.docker.com/engine/security/rootless/）；Docker daemon socket（https://docs.docker.com/engine/daemon/remote-access/）；Podman rootless（https://docs.podman.io/en/latest/markdown/podman.1.html）、Podman service（https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）、Podman 网络（https://docs.podman.io/en/latest/markdown/podman-network.1.html）。

- **[F] Docker rootless 机制**：daemon 和容器都在 user namespace 中运行；依赖 `newuidmap`/`newgidmap`；`/etc/subuid`、`/etc/subgid` 至少 65,536 个从属 UID/GID；设置后 `DOCKER_HOST=unix:///run/user/1000/docker.sock`。
  （https://docs.docker.com/engine/security/rootless/）
- **[F] 当前官方 rootless 页面只给出机制与前置条件，并指向 troubleshooting**；本调研抓取的页面没有列出端口/cgroup/存储驱动的完整限制清单。**[I]** spec 阶段应按目标 Docker 版本核对以下高风险项：<1024 端口、cgroup v2/systemd 委派、overlay 存储驱动、iptables/netfilter、NFS、AppArmor/SELinux；不要假设 rootless 与 rootful 功能等价。
- **[F] Podman rootless 的具体限制**：overlayfs 在内核 <5.12.9 的 rootless 下不支持，推荐 fuse-overlayfs；NFS 等分布式文件系统在 rootless 下不支持（不理解 user namespace）；rootless 创建网络设备当前需要 pasta。
  （https://docs.podman.io/en/latest/markdown/podman.1.html、https://docs.podman.io/en/latest/markdown/podman-network.1.html）
- **[F] containerd rootless**：非 root 用户可用 `user_namespaces(7)` 运行 containerd，推荐用 RootlessKit 与 nerdctl 的 `containerd-rootless-setuptool.sh install`；`overlayfs` snapshotter 在内核 5.11 之前（Ubuntu/Debian 内核除外）不能在 user namespace 内工作，4.18+ 可用 `fuse-overlayfs` 替代；启用 cgroup 需要 cgroup v2 + systemd。
  （https://github.com/containerd/containerd/blob/main/docs/rootless.md）
- **[I] Docker rootless 的身份边界**：rootful socket（`/var/run/docker.sock`）的访问等价 root；rootless socket 位于 `/run/user/<uid>/docker.sock`，由该用户持有。以 root/system service 运行的 appkeeper 默认访问不到某个普通用户的 rootless Docker，除非显式改变 socket/身份；这一点与 Podman rootless 相同。
  （机制与 socket 路径：https://docs.docker.com/engine/security/rootless/；socket 风险：https://docs.docker.com/engine/daemon/remote-access/）

### 5.2 Windows

- **[F] Podman 只运行 Linux 容器**：官方说明「containers do not run on any other OS because containers’ core functionality is tied to the Linux kernel」；Windows/macOS 上 `podman machine` 是必需的 VM，Windows 默认 WSL，Hyper-V 也可；`podman machine` 全部命令仅 rootless。
  （https://docs.podman.io/en/latest/markdown/podman-machine.1.html）
- **[F] Podman 的 API service 在 Windows/macOS 或面向远程服务时不可用**：`podman system service` 命令只在 Linux 上可用（文档原话：not available when the Podman command runs on Windows/macOS or against a remote service）。
  （https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）
  **[I]** 因此 appkeeper for Windows 不能假设「本机有 Podman REST」；只能通过 `podman --remote` CLI 连 Podman machine，或连远程 Linux 的 Podman service。两者都不是「Windows 原生」。
- **[F] Docker Desktop for Windows**：Linux 容器默认 WSL 2（也可 Hyper-V 或 Docker VMM Beta，均需硬件虚拟化）；**Windows 容器仅在 all-users 安装模式支持，且需 Windows 10/11 Pro/Enterprise**，per-user 安装不支持 Windows 容器；WSL 2 是默认且多数用户无需管理员权限。
  （https://docs.docker.com/desktop/setup/install/windows-install/）
- **[F] containerd 有 Windows daemon**，Windows 上通过 hcsshim 等执行；nerdctl 对 Windows 容器只是实验性支持，Linux 容器在 WSL2 已知可用。
  （https://github.com/containerd/containerd、https://github.com/containerd/nerdctl）
- **[F] runc 只支持 Linux。**
  （https://github.com/opencontainers/runc）
- **[I] 平台结论**：
  - 「Windows 上跑 Linux 容器」= 必须有 Linux VM/WSL2；这不是原生，VM 生命周期、端口转发、文件共享、systemd/服务集成都是新问题。
  - 「Windows 上跑 Windows 容器」= Docker Engine/containerd 的 Windows 路径，Podman 不支持；需要 Windows 内核与 Windows 容器镜像，和 Linux 容器是两套生态。
  - appkeeper 若以 Windows 服务（LocalSystem）运行，默认不在交互用户会话内，访问 per-user 的 Docker Desktop/Podman machine/WSL 发行版会受会话与权限限制。**[I]** 需要明确 appkeeper 的 Windows 部署形态（服务 vs 用户会话）后才能承诺容器支持。

### 5.3 macOS

- **[F] Podman on macOS 需要 VM**：`podman machine` 在 macOS 默认 libkrun，applehv 可选；VM 里跑 Linux，因此只能跑 Linux 容器。
  （https://docs.podman.io/en/latest/markdown/podman-machine.1.html）
- **[I]** Docker Desktop for macOS 同样是 Linux VM 模型（本次抓取未取得该官方页面文本，实施前按目标版本核对）；appkeeper 当前主要面向 Linux/Windows 系统服务，若要把 macOS 纳入容器支持，应作为独立平台承诺评估，不应默认继承。

---

## 6. 事实源归属：容器化后谁拥有什么

| 事实 | 原生程序（现状） | 容器（建议） |
|---|---|---|
| 期望配置/依赖顺序 | appkeeper | appkeeper |
| 进程 PID | appkeeper（`Child::id`） | 运行时（`docker/podman inspect` 的容器 PID 是 namespace/宿主视角，rootless 下还隔着 user namespace；不应作为 appkeeper 子进程 PID） |
| 退出码/退出事件 | appkeeper（`try_wait`） | 运行时（events / inspect / wait API） |
| stop/graceful timeout | appkeeper（信号 + 进程组/Job Object） | 运行时（stop API 的 timeout，最终 SIGKILL 由运行时执行） |
| restart/backoff | appkeeper 状态机 | **二选一**：运行时 restart policy，或 appkeeper 的 desired-state reconciler。不得两边同时重启 |
| 日志内容/轮转 | appkeeper pump + 文件 | 运行时 log driver；appkeeper 只做 API 代理/流式读取，除非明确选择 attach 并放弃运行时 driver |
| 健康判定 | appkeeper 三型探测 | 容器定义 healthcheck 时以运行时为准；否则 appkeeper 可对发布端口/URL 探测；`depends_on service_healthy` 应对接运行时健康态 |
| 镜像/网络/卷 | 无 | 运行时（或 compose provider） |
| 项目/应用注册与展示 | appkeeper `app_dir` | appkeeper（project 名、标签、期望状态），运行时持有实际对象 |

**[I] 关键设计约束**：appkeeper 不应把「容器」伪装成 `ManagedProgram` 的直接子进程。更合理的模型是新增一类 workload（例如 `kind = "container"`），由 appkeeper 维护 desired state，通过运行时 API 做 reconcile，再把运行时状态投影回 appkeeper 的 `starting/running/stopped/exited/fatal` 等展示状态。`backoff` 是否保留、由谁退避，必须显式决定。

---

## 7. 推荐

### 7.1 推荐方案

> **已废弃（2026-11-26）**：本节的 Docker 默认推荐已被用户否决（不需要 Docker）。原文保留
> 仅作历史对比；第二轮推荐见 §15。

**[R] 方案 A（推荐）：Docker-compatible REST 作为唯一容器集成面；Docker Engine 为默认后端，Podman Docker-compat 为 Linux 兼容后端。**

理由：

1. **一个协议覆盖两个主流运行时**：Docker 与 Podman 都提供 Docker-compatible REST；appkeeper 只维护一个客户端和一套错误/状态映射，Podman 作为 provider 而不是第二套架构。
   （https://docs.docker.com/engine/api/、https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）
2. **Docker API 的契约更适合长期客户端**：显式版本矩阵、协商、unsupported version 返回 400、向后兼容声明；Podman 明确不拒绝不支持的版本，兼容性更宽松、更需要 capability probe。
   （https://docs.docker.com/engine/api/、https://docs.docker.com/reference/api/engine/version/v1.57/、https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）
3. **Docker 的能力覆盖最完整**：容器/镜像/网络/卷/exec/events/logs/inspect/health 都是 daemon 一等对象；Compose 的 depends_on/healthcheck 可以直接映射。
   （https://docs.docker.com/engine/network/、https://docs.docker.com/storage/volumes/、https://docs.docker.com/engine/logging/configure/、https://docs.docker.com/compose/how-tos/startup-order/）
4. **跨平台性最好**：Linux 原生、Windows 上 Linux 容器经 WSL2/Hyper-V、Windows 容器仅在 all-users + Pro/Enterprise；Podman 的 REST service 在 Windows/macOS 本机不可用，只能连 VM/远程。
   （https://docs.docker.com/desktop/setup/install/windows-install/、https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）
5. **appkeeper 已有可复用的传输底座**：Unix socket / Windows 命名管道 / TCP 的 `Conn` 抽象与 HTTP/1.1 客户端已在 `src/transport.rs`、`src/client.rs`，新增 Docker API 客户端不需引入通用 HTTP 栈。
   （仓库事实）

**[R] 方案 B（Linux-only、rootless 优先时的合理变体）：Podman 为主，Docker 为可选。**

前提是产品明确接受：

- 只承诺 Linux 主机；Windows/macOS 只通过 Podman machine/远程 Linux 提供「非原生」支持。
- appkeeper 与 Podman 的身份边界一致（系统级 appkeeper ↔ rootful Podman，或每用户 appkeeper ↔ 该用户 rootless Podman）。
- 接受 `podman system service` 作为按需 systemd 服务，或只用 CLI + 外部 Compose provider。
- 接受宿主机重启后的容器恢复依赖 `podman-restart.service` 或 systemd unit，而不是 appkeeper 单独保证。

如果这些前提成立，Podman 的 rootless/daemonless 特性比 Docker 更贴合 Linux 单机；否则不要为了「daemonless」牺牲跨平台与 API 契约。

### 7.2 明确不建议

- **[R] 不建议直接 runc**：见 §3.4，工程范围等于自研容器引擎；官方也明确它是低层工具、主要给上层软件用。
- **[R] 不建议直接 containerd**：见 §3.3，gRPC/Go 生态 + 无 Compose + 需自建镜像/网络/CLI 体验；除非产品要变成 Kubernetes 类平台。
- **[R] 不建议 nerdctl 作为主集成面**：没有自有 API；CLI 输出/退出码不是稳定契约；Windows 容器实验性；只能作为「环境里只有 containerd 且用户坚持」的兜底 adapter。
- **[R] 不建议 Docker + Podman 两套并行后端代码**：二者共享 Docker-compatible API，应该是一个客户端 + provider 能力矩阵，而不是两套生命周期实现。
- **[R] 不建议做「通用 OCI 引擎抽象」覆盖 runc/containerd/Docker/Podman**：四者能力层级差异太大，抽象只能取最小公分母（例如放弃 health/log driver/network/volume），反而丢失 Compose 风格的关键能力。抽象应停在「容器 workload 的领域端口」这一层，Docker-compatible REST 只是该端口的一个 adapter。

### 7.3 单机 Compose 风格的两种产品路径（spec 必须先选）

**[I] 路径 1：扩展 appkeeper 自己的 TOML，而不是读 `docker-compose.yml`。**

- `app` ≈ Compose project，`program` ≈ service；新增容器字段（image/build、ports、volumes、networks、healthcheck、depends_on condition 等）。
- 优点：与现有 `app_dir`、`compose up`、控制面、Web UI、日志/健康投影同源；不需要引入 Compose parser/provider。
- 缺点：不是标准 Compose 文件，用户不能直接复用现有 `docker-compose.yml`。

**[I] 路径 2：直接消费标准 Compose 文件，委托 `docker compose` 或 `podman compose`。**

- 优点：规范兼容、生态熟悉、少写编排语义。
- 缺点：appkeeper 变成 Compose CLI 的包装器；状态、日志、健康、项目资源的事实源在外部工具/运行时；流式进度、错误映射、`down -v`、profiles、orphan 清理都要额外对接；并且 `podman compose` 仍依赖外部 provider。
- **[R]** 若走路径 2，应明确「appkeeper 不拥有容器生命周期事实」，只做声明、调用、状态聚合与展示；不要同时保留自己的 7 态重启逻辑。

**[R]** 不建议两条路径同时做。先选一条作为 v1 的产品边界。

---

## 8. 风险清单

1. **事实源双写/双重重启**：运行时的 `restart` 与 appkeeper 的 `restart` 同时生效，会出现重启风暴、退避不一致、状态显示错误。必须规定「一个 workload 只有一个重启执行者」。
   （依据：Docker restart 由 daemon 执行：https://docs.docker.com/engine/containers/start-containers-automatically/；Podman 由 conmon/systemd：https://docs.podman.io/en/latest/markdown/podman-run.1.html）
2. **权限模型错位**：Docker socket 等价 root；Podman socket 等价该用户的全部容器控制；rootless 容器跨用户不可见。appkeeper 控制面鉴权再强，也无法改变运行时 socket 的权限边界。
   （https://docs.docker.com/engine/daemon/remote-access/、https://docs.podman.io/en/latest/markdown/podman-system-service.1.html、https://docs.podman.io/en/latest/markdown/podman.1.html）
3. **运行时不是「自带」的**：Docker/Podman 需预装并运行；Podman REST 需 `podman.socket`；Docker Desktop 需用户会话/VM；Windows 服务形态可能访问不到用户级 runtime。appkeeper「单二进制零依赖」的卖点会被削弱。
4. **日志/轮转冲突**：appkeeper 自管日志 vs 运行时 driver；Docker 默认 `json-file` 不轮转、Podman 默认 `journald`；容器删除后日志保留策略不同。
   （https://docs.docker.com/engine/logging/configure/、https://docs.podman.io/en/latest/markdown/podman-run.1.html）
5. **健康语义不一致**：appkeeper 的 `start_period/retries/restart_on_unhealthy` 与 Docker/Podman healthcheck 字段接近但不等价；Compose `service_healthy` 只认运行时 healthcheck。两边都判会得出不同结论。
   （https://docs.docker.com/compose/how-tos/startup-order/、https://docs.podman.io/en/latest/markdown/podman-run.1.html）
6. **Podman 兼容层不是 Docker 等价物**：Docker v1.40 兼容层、版本不拒绝、endpoint 覆盖/字段差异；必须 capability probe 与降级。
   （https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）
7. **Windows 平台承诺不清**：Linux 容器需 VM/WSL2；Windows 容器需 Windows 内核 + all-users + Pro/Enterprise；Podman 不支持 Windows 容器。不同承诺对应完全不同的测试矩阵。
   （https://docs.docker.com/desktop/setup/install/windows-install/、https://docs.podman.io/en/latest/markdown/podman-machine.1.html）
8. **命名/CLI 冲突**：`ak compose up` 已用于原生程序声明式启动；新增容器 Compose 需要新的子命令/文件语义，否则用户无法区分。
   （仓库：`README.md`、`src/main.rs`）
9. **配置兼容**：`AppRaw`/`ProgramRaw` 使用 `deny_unknown_fields`，新增容器字段必须显式建模并保持旧配置可解析；不能把容器字段塞进 `command` 字符串糊过去。
   （`/data/workbench/repos-ai/appkeeper/src/config.rs`）
10. **资源限制/rootless cgroup**：容器 CPU/内存限制、cgroup v2 委派、rootless 下 cgroup 控制是平台相关能力；现有 appkeeper 配置没有这些字段。
11. **镜像供应链/registry 认证**：pull policy、digest 固定、私有 registry 凭据、离线环境；Compose 有 `pull_policy`/`build`，appkeeper 目前没有容器镜像概念。
12. **编排范围蔓延**：一旦支持 `build`、profiles、secrets、configs、deploy、swarm/overlay，就超出「单机」；spec 应明确只做单机子集。
13. **卸载/清理语义**：appkeeper 的 `remove` 当前只删注册记录、保留外部部署与日志；容器化的 `down` 是否删网络/卷/镜像、是否删数据，必须单独定义，不能沿用原生程序语义。
14. **测试环境**：CI 是否允许 Docker/Podman（特权、rootless、WSL）；e2e 需要覆盖 rootful/rootless、无 runtime、Podman-compatible、Windows 路径，成本显著上升。

---

## 9. spec 阶段必须拍板的问题（不替用户定产品范围）

1. **「Compose 风格」指什么**：复用标准 `docker-compose.yml`，还是 appkeeper 自己的 TOML 扩展？是否要求兼容 Compose 的 profiles/build/secrets/configs？
2. **容器与原生程序是否可混合**：同一 app 内既有 `command` 程序又有容器？`depends_on` 跨类型是否允许？`priority` 是否统一排序？
3. **平台承诺**：Linux rootful/rootless、Windows Linux 容器（WSL2/Hyper-V）、Windows 容器、macOS，各自是「支持/实验/不支持」哪一档？
4. **身份与权限**：appkeeper 以 root 系统服务运行，还是每用户运行？是否接受「系统 appkeeper 管不到用户 rootless 容器」？是否提供多用户实例？
5. **运行时供给**：appkeeper 是否负责安装/启动 Docker/Podman/`podman.socket`？runtime 缺失时 `compose up` 的退出码/提示/降级是什么？是否仍坚持「不隐式拉起外部 daemon」？
6. **事实源归属**：PID/退出/stop/restart/logs/health 分别由谁拥有？appkeeper 是否只做 desired-state reconcile？是否保留 `backoff` 状态？
7. **重启策略**：用运行时 restart policy，还是 appkeeper 自己的退避？`unless-stopped` 的「用户停止记录」由 appkeeper `state_dir` 还是运行时持有？
8. **日志策略**：使用运行时 log driver 并代理读取，还是 attach 到 appkeeper pump？轮转归谁？Web UI 日志页/`ak log` 的语义如何保持？
9. **健康策略**：容器自带 healthcheck 与 appkeeper 探测同时存在时的优先级？`restart_on_unhealthy` 是否映射到运行时的 `--health-on-failure`？
10. **项目/资源命名与生命周期**：app 名与 Compose project 名、容器/网络/卷前缀、冲突检测、孤儿清理、`down` 是否删卷/镜像、`remove` 语义。
11. **网络模型**：每个 app 一个默认网络还是共享网络？端口发布冲突、DNS/别名、host 网络、rootless pasta/slirp 差异。
12. **存储模型**：managed volume 与 bind mount 的路径语义（相对 app 目录？绝对路径？Windows 路径？）、卷迁移/备份、权限（UID/GID 映射）。
13. **镜像策略**：pull always/if-not-present/never、digest 固定、registry 认证、离线导入、build 是否支持（若支持，BuildKit 依赖）。
14. **API/CLI 表面**：新增哪些子命令（避免与 `ak compose up` 冲突）、`--json` 契约、退出码、错误映射（404/409/500 与运行时错误）。
15. **控制面与 Web UI**：容器状态如何投影到 `StatusDoc`/`ProgramInfo`？日志/健康/端口/镜像字段如何展示？是否引入新的 pending/apply 语义？
16. **安全边界**：是否允许 appkeeper 控制面用户间接获得 runtime socket 的 root 等价权限？TCP 暴露 runtime API 是否一律禁止？TLS 要求？
17. **可观测性**：容器事件（create/start/die/health_status）如何进入 appkeeper 事件流/WS 推送？是否持久化退出历史？
18. **测试矩阵与发布**：CI 是否跑 rootful Docker、rootless Docker、Podman compat、无 runtime、Windows WSL；benchmark/e2e 是否把容器场景纳入。

---

## 10. 来源索引（官方一手）

**appkeeper 仓库事实**

- `/data/workbench/repos-ai/appkeeper/src/program.rs`（7 态、spawn、stop、process group、Job Object）
- `/data/workbench/repos-ai/appkeeper/src/config.rs`（`ProgramRaw`、`ResolvedProgram`、health、restart、log、deny_unknown_fields）
- `/data/workbench/repos-ai/appkeeper/src/transport.rs`、`src/client.rs`（Unix socket/npipe/TCP、HTTP/1.1 客户端）
- `/data/workbench/repos-ai/appkeeper/openspec/specs/configuration/spec.md`
- `/data/workbench/repos-ai/appkeeper/openspec/specs/process-management/spec.md`
- `/data/workbench/repos-ai/appkeeper/README.md`、`src/main.rs`（`ak compose up` / `.appkeeper.toml`）

**Podman**

- https://docs.podman.io/en/latest/markdown/podman.1.html
- https://docs.podman.io/en/latest/markdown/podman-system-service.1.html
- https://docs.podman.io/en/latest/_static/api.html
- https://docs.podman.io/en/latest/_static/swagger.yaml
- https://docs.podman.io/en/latest/markdown/podman-machine.1.html
- https://docs.podman.io/en/latest/markdown/podman-compose.1.html
- https://docs.podman.io/en/latest/markdown/podman-run.1.html
- https://docs.podman.io/en/latest/markdown/podman-healthcheck-run.1.html
- https://docs.podman.io/en/latest/markdown/podman-logs.1.html
- https://docs.podman.io/en/latest/markdown/podman-network.1.html
- https://docs.podman.io/en/latest/markdown/podman-volume.1.html

**Docker**

- https://docs.docker.com/engine/api/
- https://docs.docker.com/reference/api/engine/version/v1.57/
- https://docs.docker.com/engine/daemon/remote-access/
- https://docs.docker.com/engine/security/rootless/
- https://docs.docker.com/engine/logging/configure/
- https://docs.docker.com/engine/containers/start-containers-automatically/
- https://docs.docker.com/engine/network/
- https://docs.docker.com/storage/volumes/
- https://docs.docker.com/compose/how-tos/startup-order/
- https://docs.docker.com/desktop/setup/install/windows-install/
- https://docs.docker.com/reference/dockerfile/（`HEALTHCHECK`）
- https://docs.docker.com/reference/api/engine/version/v1.57/（`Health`/`HealthConfig`/`HealthcheckResult` schema 索引与 `GET /containers/{id}/json`）

**OCI / containerd / nerdctl / Compose**

- https://github.com/opencontainers/runc
- https://github.com/opencontainers/runtime-spec
- https://github.com/containerd/containerd
- https://github.com/containerd/containerd/blob/main/docs/getting-started.md
- https://github.com/containerd/containerd/blob/main/docs/rootless.md
- https://pkg.go.dev/github.com/containerd/containerd/v2/client
- https://github.com/containerd/nerdctl
- https://github.com/compose-spec/compose-spec

---

# 第二轮追加（2026-11-26）：Docker 出局后的 Podman / containerd 复核

> 本节是第二轮追加，不覆盖第一轮原文。第一轮的「Docker Engine 为默认后端」推荐已被用户
> 明确否决（**不需要 Docker**），因此本轮只在 **Podman** 与 **containerd** 之间重新评估，
> 并纠正第一轮中若干过强或过弱的结论（尤其 containerd 的重启策略、Podman CLI 的机器接口
> 可行性、Rust 绑定成本）。第一轮中的 Docker 事实保留作历史与对照，不再作为选型依据。

## 11. 本轮结论速览

**[R] 在「appkeeper 继续拥有 restart/backoff/depends_on/unless-stopped」的前提下，最贴合的是
Podman CLI（分离容器 + appkeeper 自管 reconcile），不是 Podman REST，也不是 containerd。**

- **[R] 首选：Podman CLI。** appkeeper 仍然是唯一的监督者与事实源；Podman 只作为「容器执行
  适配器」。理由：无需常驻服务、rootless 友好、容器/镜像/网络/卷/端口/DNS/日志/健康检查
  能力完整；退出码、`--format json`、`wait` 有文档化契约；容器在 appkeeper 退出后存活且
  可通过 name + label 重新认领。
- **[R] 次选：Podman REST（可选第二形态）。** 版本化 HTTP API 比 CLI 更像长期契约，但需要
  常驻 `podman system service`（systemd socket activation，或 appkeeper 自拉私有 unix socket）；
  用户已表示 `podman.socket` 可能不合适。API 版本协商宽松（不拒绝不支持的版本）、无 C ABI、
  logs 需要 Docker stdcopy 解复用，因此不作为第一期。
- **[R] containerd 不是第一期方案。** 它是「给编排器嵌入的运行时」，核心不提供 bridge 网络、
  端口发布、容器名 DNS、管理卷、日志持久化/轮转、Docker 式健康检查、Compose。要组成完整
  管理方案必须补 CNI + nerdctl 级组件；在 Rust 侧还要维护 gRPC/protobuf 与 FIFO/cio。
  只有「必须 Windows 容器」或「产品要变成 K8s 级平台」时才值得。
- **[F] 纠正第一轮：containerd 有一个官方 restart monitor 插件**（`plugins/restart`），实现
  `no/always/on-failure/unless-stopped`，默认 10s reconcile，通过 `containerd.io/restart.*`
  标签驱动；它不是 core 生命周期的一部分，但默认编译进 containerd 2.x，nerdctl 的
  `--restart` 依赖它。appkeeper 只要**不写这些标签**（使用 nerdctl 时传 `--restart=no`），
  就不会与 appkeeper 的重启/退避竞争。
- **[F] 纠正第一轮：Podman CLI 不是「没有机器接口」。** `podman ps/inspect --format json`、
  `podman events --format json`（JSON Lines）、`podman wait`（stdout 退出码）以及文档化的
  125/126/127 退出码，足以构成受控的机器接口；但它**没有正式稳定性承诺**，必须版本探测 +
  契约测试 + 容忍未知字段。
- **[F] 本轮实测环境**：Podman 6.2.1（rootless，runc 1.5.3，conmon 2.2.1）、containerd 2.4.2、
  Docker 29.10.1（仅对照）。所有标注 [E] 的行为均为本机实测；版本号只代表本轮环境，实施前
  须按目标发行版复核。

### 11.1 本轮验证环境与方法

- **[E] 环境**：Linux x86_64；非 root 用户（uid 1000）；Podman rootless；containerd 的
  root 属主 socket（`/run/containerd/containerd.sock`，0660 root:root）对普通用户不可访问，
  因此 containerd 的结论以官方文档/源码为主，未在本机跑 task。
- **[E] Podman 实测覆盖面**：`create/start/wait/stop/rm/inspect/ps/logs/events/kill/pause/
  unpause/container exists`；`podman run` 前台/后台；`--rm`；`--restart=no`；`--sig-proxy`；
  SIGTERM/SIGKILL 对客户端；`podman system service` + `curl --unix-socket` 的
  `/v4.0.0/libpod/*` 与 `/v1.40/*` 端点。
- **[E] 环境限制**：本机 rootless 默认网络驱动 pasta 因 `/dev/net/tun` 缺失而失败，因此容器
  测试统一使用 `--network=none`。网络/端口发布/DNS 的结论以官方文档为准，未在本机做全链路
  验证；这本身也说明 rootless 网络依赖宿主机能力，不能假设「装上就能用」。
- **[I] 版本假设**：Podman 6.x 与 5.x 的 CLI/JSON 字段存在差异（如 `podman wait --condition`
  的实现），实施前必须锁定并测试目标版本；不要按「最新文档」直接承诺。

### 11.2 一句话结论

**[R] Podman CLI（分离容器）是第一期唯一同时满足「不需要 Docker」「不需要常驻服务」「保留
appkeeper 全部编排语义」三项约束的方案；Podman REST 是可选升级；containerd 需要先补一个
nerdctl 级的完整管理层，第一期不划算。**

---

## 12. A. Podman CLI 的实际可行性

### 12.1 生命周期命令矩阵（实测）

| 操作 | 命令 | 实测结果 | 结论 |
|---|---|---|---|
| 创建 | `podman create --name X --label k=v IMAGE CMD` | rc=0，stdout 打印容器 ID | 可用；重名 rc=**125** |
| 启动 | `podman start X` | rc=0；已运行 rc=0（幂等）；已退出 rc=0（重新启动） | 可用；**start 幂等** |
| 等待退出 | `podman wait X` | 打印容器退出码到 **stdout**，Podman 自身 rc=**0** | 退出码必须解析 stdout，不能看进程退出码 |
| 多容器等待 | `podman wait A B` | 按参数顺序换行打印（实测 `5\n6`） | 可用 |
| 等待条件 | `podman wait --condition=exited X` | 可用，阻塞到退出并打印退出码 | 可用 |
| 等待条件 | `podman wait --condition=next-exit X` | **Podman 6.2.1 报错** `unknown container state: next-exit: invalid argument`，rc=125 | 文档存在但本版本不可用 |
| 缺失容器 | `podman wait no-such` | rc=125；`--ignore` 时打印 `-1` 且 rc=0 | 可用 |
| 停止 | `podman stop --time N X` | rc=0；超时后 SIGKILL，退出码 137；已停止 rc=0 | 可用；**stop 幂等** |
| 删除 | `podman rm -f X` | rc=0；缺失时 rc=**1** | 与文档的 125 约定不一致 |
| 查询 | `podman inspect X --format json` | `State.Status/ExitCode/Pid/Running/Restarting/OOMKilled`、`HostConfig.RestartPolicy` 等 | 字段完整；缺失 rc=125 |
| 列表 | `podman ps -a --filter label=k=v --format json` | 数组；含 `Id/Names/State/Status/ExitCode/Pid/Labels/Networks/Ports/Mounts/Created/StartedAt/ExitedAt/Restarts` | 可用 |
| 日志 | `podman logs [--tail N] [-f] X` | 纯文本（stdout/stderr 合并输出）；**没有 `--format`** | 只能当文本流，不能当结构化接口 |
| 事件 | `podman events --format json --filter container=X` | JSON Lines；`died` 事件带 `ContainerExitCode` | 可用，但见 §12.2 的丢失语义 |
| 存在性 | `podman container exists X` | 存在 rc=0；不存在 rc=**1** | 可用 |

**[F] 文档化退出码约定**：125 = Podman 自身错误；126 = 容器命令不可执行；127 = 容器命令
找不到；否则 Podman 返回容器命令的退出码。
（https://docs.podman.io/en/latest/markdown/podman.1.html）

**[E] 但约定并非处处一致**：`podman rm` 缺失返回 1、`podman container exists` 缺失返回 1，
而不是 125。**不要用一个「统一错误码映射表」假设所有子命令一致**；应按子命令分别建模。

### 12.2 CLI 状态/错误/事件能否作为稳定机器接口

**[F] 有明确的机器可读输出**：

- `podman ps --format json`：文档明确「Pretty-print containers to JSON or using a Go template」，
  并列出 `.AutoRemove/.ExitCode/.Exited/.ExitedAt/.Status/.Labels/.Pid` 等占位符。
  （https://docs.podman.io/en/latest/markdown/podman-ps.1.html）
- `podman inspect --format json`：文档给出 Go template 占位符，JSON 输出即 libpod 的
  `Container` 结构（`State`/`HostConfig`/`Config`/`NetworkSettings` 等）。
  （https://docs.podman.io/en/latest/markdown/podman-inspect.1.html）
- `podman events --format json`：文档明确「Format the output to JSON Lines or using the given
  Go template」，示例为每行一个 JSON 对象；`died` 事件包含 `ContainerExitCode`。
  （https://docs.podman.io/en/latest/markdown/podman-events.1.html）
- `podman wait`：文档明确「Waits on one or more containers to stop ... the containers' return
  codes are printed separated by newline in the same order as they were given」。
  （https://docs.podman.io/en/latest/markdown/podman-wait.1.html）

**[F] 但事件/日志有明确语义缺陷**：

- 事件默认 logger 是 **journald**，可改为 `file`；只接受 `file`/`journald`；`none` 会
  **完全禁用事件**（`podman events` 什么都收不到）。
  （https://docs.podman.io/en/latest/markdown/podman-events.1.html）
- 事件默认**只显示新事件**；没有 `since`/`until` 就不重放历史。事件流不是可持久化游标。
  （同上）
- `podman logs` 是「batch-retrieves whatever logs are present」；与 `podman run` 组合不保证
  顺序；容器被删除时存在「日志文件先被删、`podman logs` 后读」的竞态。
  （https://docs.podman.io/en/latest/markdown/podman-logs.1.html）
- `podman logs` **没有 `--format json`**，只有文本；若要结构化必须 `--log-driver=k8s-file`
  并自行解析 CRI 行格式，或者干脆把文本灌进 appkeeper 的 pump。

**[E] 实测还发现两处「文档与实现不一致」**：

- `podman wait --condition=next-exit` 在 6.2.1 直接报错（见 §12.1），尽管文档列为
  Docker-compatible condition。
- `podman rm` 缺失容器的退出码是 1，不是文档的 125。

**[I] 结论**：Podman CLI 可以作为**受控的、版本锁定的外部工具契约**，但不能当作「稳定 API」：

1. **版本探测**：启动时 `podman version --format json` / `podman info --format json`，读取
   `Version.Version`、`Host.Security.Rootless`、`Host.OCIRuntime.Name`，不满足最小版本就明确
   失败；不要静默降级。
2. **容忍解析**：JSON 解析必须允许未知字段、字段缺失、`null`；不要 `deny_unknown_fields`。
3. **契约测试**：CI 里对目标 Podman 版本跑「create → start → exit → wait → inspect →
   logs → rm」全链路，断言退出码/字段/事件；升级 Podman 视为 breaking change。
4. **不要用事件作为唯一退出源**：退出码以 `podman wait`（默认 condition=`stopped`）或
   `inspect .State.ExitCode` 为准；事件只用于观测/推送。
5. **不要用 `--rm` 直到退出码与日志都消费完**：`--rm -d` 的竞态会丢退出码（见 §12.4）。

**[R] 若「稳定契约」是硬需求，Podman REST 比 CLI 更合适**（见 §12.7），但代价是常驻服务；
这与用户「podman.socket 可能不合适」的约束冲突，因此第一期仍建议 CLI。

### 12.3 `restart=no` 下 appkeeper 是否可控制重启

**[F] Podman 的 `--restart` 语义**：

- 取值 `no`（默认）、`on-failure[:max_retries]`、`always`、`unless-stopped`。
- 「Restart policy does not take effect if a container is stopped via the `podman kill` or
  `podman stop` commands.」
- `unless-stopped` 与 `always` 的差异是「用户显式 stop 过的容器在系统重启后不恢复」。
- 「When running containers in systemd services, use the restart functionality provided by
  systemd.」
  （https://docs.podman.io/en/latest/markdown/podman-run.1.html）
- 宿主机重启后的恢复依赖 `podman-restart.service`（systemd），不是 `--restart` 单独保证。
  （同上）

**[E] 实测 `--restart=no`**：`podman run -d --restart=no` 后 `podman kill`，容器
`State.Status=exited`、`ExitCode=137`、`Restarting=false`，**不会自动重启**；随后
`podman start` 可重新拉起。

**[F] 健康检查的自动动作**：`--health-on-failure` 默认 `none`，可选 `kill/restart/stop`；
文档明确「Do not combine the `restart` action with the `--restart` flag」。
（https://docs.podman.io/en/latest/markdown/podman-run.1.html）

**[I] 因此 appkeeper 必须显式保持三条纪律**：

1. 容器一律 `--restart=no`（缺省即是），**永远不设置** `always/on-failure/unless-stopped`。
2. `--health-on-failure=none`（缺省即是），不要让 Podman 因健康失败而重启/停止。
3. 不启用 Quadlet / `podman generate systemd` / `podman-restart.service`，否则 systemd 会成为
   第二个重启执行者。

**[R] 这样 appkeeper 的 7 态状态机、指数退避、`exit_codes`、`startsecs/startretries`、
`stop_timeout`、`unless-stopped` 的用户停止记录全部保持原语义**；Podman 只是「执行 + 报告
退出码」的被执行者。**重启执行者只有一个：appkeeper。**

### 12.4 appkeeper 退出后容器是否存活 / 可重新认领

**[F] Podman 是 daemonless 的**：容器进程由 conmon 等持有，`podman` CLI 本身不常驻；容器的
元数据持久化在 Podman 数据库（默认持久，`--transient-store` 才改成非持久）。
（https://docs.podman.io/en/latest/markdown/podman.1.html）

**[E] 实测**：

- **detached 容器在 Podman 客户端退出后继续运行**；新的 `podman` 进程可以 `inspect`/`ps`/
  `wait` 到它（`podman wait` 跨进程可用）。
- **前台 `podman run` 的客户端被 SIGKILL** 后，容器**继续运行**（成为 orphan，父进程是
  conmon，不是 appkeeper）；必须显式 `podman stop/rm` 才能清理。
- **前台 `podman run` 的客户端收到 SIGTERM** 时，默认 `--sig-proxy=true` 会把信号转发给容器
  进程（用 `setsid` 启动时实测容器收到 `GOT_TERM` 并正常退出）；但**没有自动的超时升级**：
  如果容器不处理 TERM，客户端会一直等（本机实测会挂住），appkeeper 必须自己实现
  「TERM → 等待 `stop_timeout` → `podman kill`/`podman rm -f`」。
- **`--rm -d` 的竞态**：容器退出后立即被删除；如果 appkeeper 的 `podman wait` 在删除之后才
  启动，会得到 `Error: no such container`（rc=125），**退出码永久丢失**。实测：
  `podman run -d --rm ... 'sleep 1; exit 13'`，立刻 `podman wait` 得到 13；若等 3s 再
  `podman wait` 则 125。

**[I] 重新认领（re-adoption）的可行契约**：

- 容器使用**稳定名字**（如 `ak-<app>-<program>`）和**归属标签**（如
  `io.appkeeper.app=<app>`、`io.appkeeper.program=<program>`、
  `io.appkeeper.spec-hash=<hash>`）。
- 启动时 `podman ps -a --filter label=io.appkeeper.app=<app> --format json` 列出全部已知容器；
  用 `inspect` 读取 `State.Status/ExitCode/Pid`，与 appkeeper 的内存/落盘状态对账：
  - 容器 running 但 appkeeper 认为 stopped → 视为 drift：按策略 adopt 或 `podman rm -f` 后重建。
  - 容器 exited 但 appkeeper 认为 running → 读取退出码，进入 `exited/backoff`，按 appkeeper
    的重启策略决定是否 `podman start` 或重建。
  - 容器不存在但 appkeeper 认为 running → 进入 `exited`（无法得知退出码），按策略重启。
- **spec 变化**（镜像/命令/环境/端口/卷）→ `podman rm -f` 旧容器 + `podman create` 新容器；
  不要用 `podman start` 假装「重启」。
- **不要用 `--rm`** 作为默认；由 appkeeper 在「退出码 + 日志都消费完」之后显式 `podman rm`。
  否则退出码/日志的竞态无法闭合。

**[R] 结论：容器在 appkeeper 退出后存活是「可接受且可重新认领」的**，但 appkeeper 必须新增
「启动时 orphan 对账」和「停止时显式 `podman stop/rm`」两条路径；这两条路径不能靠现有的
`killpg`/Job Object 语义替代。

### 12.5 两种可实现的集成子形态

| 维度 | 形态 A：前台子进程（`podman run` 作为 `Command::spawn` 的子进程） | 形态 B：分离容器（`create/start`，appkeeper 自管 reconcile） |
|---|---|---|
| 退出码 | 直接来自 `Child::try_wait`（Podman 进程退出码 = 容器退出码） | `podman wait`（stdout）或 `inspect .State.ExitCode` |
| 日志 | 直接读子进程 stdout/stderr 管道，现有 pump 几乎不改 | `podman logs -f` 子进程 → pump；或 `--log-driver=k8s-file` 后自行读取 |
| 停止 | SIGTERM 给客户端（默认代理给容器）→ 超时后必须 `podman kill/rm -f` | `podman stop --time N` → `podman rm -f` |
| appkeeper 崩溃 | 容器成为 orphan，需启动时按 label 清理/认领 | 同左；容器本身就是一等对象，对账更自然 |
| PID | `Child::id()` 是 Podman 客户端 PID，不是容器 PID | `inspect .State.Pid` 是宿主 PID（rootless 下是该用户 PID 命名空间内的 PID） |
| 重启 | appkeeper 重新 spawn（配合 `--replace` 处理同名 orphan） | `podman start` 或重建 |
| 代码侵入 | 最小（复用现有 7 态/退避/日志/健康） | 中（新增 wait/logs 子进程与对账） |
| 语义正确性 | 把容器「伪装成子进程」，SIGKILL 会留下 orphan | 容器是一等 workload，停止/清理显式 |
| 适合 | 想最小改动、先跑通 | 想长期正确、可观测、可对账 |

**[R] 第一期建议形态 B（分离容器）**：容器不是 appkeeper 的子进程，不应再伪装成
`ManagedProgram` 的直接子进程；用稳定 name + label 作为身份，用 `wait/inspect` 作为退出源，
用 `logs -f` 作为日志源，用 `stop/rm` 作为停止/清理。这样「appkeeper 退出后容器存活」不再
是异常，而是可对账的正常状态。

**[I] 形态 A 仍可作为「最小可行迁移」**：如果第一期只想复用现有 `program.rs`，可以把
`podman run` 当成一个普通程序，但必须补上：
- 超时后的 `podman kill`/`podman rm -f`（不能只 SIGKILL 客户端）；
- 启动时的 orphan 检测（`podman ps -a --filter name=...`）；
- `--replace` 或先 `rm -f` 再 `run`，避免同名冲突；
- 明确 `ps` 显示的是 Podman 客户端 PID 还是容器 PID（两者不同）。

### 12.6 libpod Go bindings / C ABI / Rust FFI

**[F] 官方明确 libpod Go 库不稳定**：

> "The libpod library is not stable and we do not support use cases outside of this repository.
> The API can change at any time even with patch releases.
> If you need a stable interface Podman provides a HTTP API which follows semver ...
> We also provide stable go bindings to talk to the api service from another go program,
> see the pkg/bindings directory."
>
> （https://github.com/containers/podman/blob/main/libpod/doc.go）

**[F] Go bindings 需要 Podman service 在运行**：

> "The bindings require that the Podman system service is running for the specified user.
> This can be done with systemd using the systemctl command or manually by calling the
> service directly."
>
> （https://pkg.go.dev/github.com/containers/podman/v5/pkg/bindings）

**[F] 官方稳定接口是 HTTP API + Go bindings**：

- REST 分两层：Docker-compatible 层（官方称支持 Docker v1.40）+ Podman 原生 Libpod 层。
- 「Both APIs are versioned, but the server does not reject requests with an unsupported
  version set.」
- 「the API grants full access to all Podman functionality, and thus allows arbitrary code
  execution as the user running the API.」
  （https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）

**[F] 没有官方 C ABI**：Podman 官方文档只承诺 HTTP API 与 Go bindings；没有 C 头文件/
`c-shared` 导出。**[I] 用 cgo 包 Go bindings 仍然需要 REST service**，因为 bindings 本身就是
REST 客户端；因此 cgo 不会带来「脱离 service」的收益，只会增加：

- Go runtime 嵌入（二进制体积、线程、信号处理与 Rust 运行时的冲突面）；
- cgo 跨语言调用（panic 不能跨 FFI、内存所有权、错误转换）；
- 交叉编译/CI（需要 Go 工具链 + 目标平台 C 工具链）；
- 版本绑定（Go module 版本与 Podman 版本耦合）。

**[R] 明确回答「Podman REST 是否唯一非 CLI 官方接口」：是的。** Podman 的官方非 CLI 接口
只有 **HTTP API**（Docker-compat + Libpod）以及作为其客户端的 **Go bindings**；`libpod` Go
包被官方明确标注不稳定；没有稳定 C ABI，也没有其他官方 SDK。Rust 侧只有 CLI 子进程或 HTTP
客户端两条路。**不要为 cgo 桥接投入。**

**[F] 第三方 Rust crate 的兼容性风险**：`podman-api` 0.11.0（2026-02-13）自述
「Latest version of this crate targets libpod API version: v4.5.1」；而本轮 Podman 是 6.2.1
（Libpod API 6.2.1）。**它落后两个大版本**，且是第三方维护（vv9k/podman-api-rs）。
（https://lib.rs/crates/podman-api、https://github.com/vv9k/podman-api-rs）

### 12.7 Podman REST 实测

**[E] 启动方式**：`podman system service --time 0 unix:///tmp/.../podman.sock` 可绑定任意
unix socket 路径；rootless 下 socket 权限 `srw-------`（0600），属主是该用户。也可用 systemd
socket activation；`--time` 默认 5 秒空闲退出，`0` 表示不退出；只支持一个监听 socket。
（文档：https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）

**[E] 版本头与端点**：

| 观测 | 值 |
|---|---|
| 未版本化 `GET /_ping` | 200，`OK` |
| `GET /v4.0.0/libpod/_ping` | 200，`Api-Version: 1.44`，`Libpod-Api-Version: 6.2.1`，`MinAPIVersion: 4.0.0` |
| `GET /v4.0.0/libpod/version` | 200，`Components` 含 Podman Engine 6.2.1 / conmon 2.2.1 / runc 1.5.3 |
| `GET /v4.0.0/libpod/containers/json?all=true` | 200，数组，字段含 `State/Status/ExitCode/Pid/Labels/Names/Networks/Ports/Mounts/Restarts` |
| `GET /v1.40/containers/json?all=true` | 200，Docker-compat 字段（`Id/Names/State/Status/HostConfig/NetworkSettings/...`） |
| `POST /v4.0.0/libpod/containers/<id>/wait?condition=exited` | 200，`Content-Type: text/plain`，body 是裸退出码（如 `42`） |
| `POST /v1.40/containers/<id>/wait` | 200，`application/json`，body `{"StatusCode":42,"Error":null}` |
| `GET /v4.0.0/libpod/containers/<id>/logs` | 200，chunked，Docker **stdcopy 复用帧**（8 字节头：stream type + 4 保留 + 4 长度） |
| `GET /v4.0.0/libpod/events?stream=false` | 200，Docker 风格 envelope（`Type/Action/Actor/scope/time/timeNano/status`） |
| `GET /v99.0.0/libpod/containers/json` | **200**（不拒绝不支持的版本） |
| 不存在容器 | 404，body `{"cause":"no such container","message":"...","response":404}` |

**[E] 关键兼容性事实**：

- **libpod 与 Docker-compat 的 wait 返回格式不同**：libpod 是纯文本退出码，Docker-compat 是
  `{"StatusCode":...}` JSON。
- **Docker-compat 的错误体不是 Docker 的 `{"message":...}`**，而是 libpod 的
  `{"cause","message","response"}`；按 Docker 错误 schema 解析会失败。
- **logs 是 Docker 复用流**，Rust 侧需要实现 8 字节帧头解复用（或只读 stdout 流）。
- **版本协商宽松**：`/v99.0.0` 也返回 200；不能靠「版本前缀」保证行为，必须 capability probe。
- **events 是 Docker envelope**，与 CLI 的 JSON Lines 字段不同（CLI：`ID/Image/Name/Status/
  time/timeNano/Type/Attributes`；API：`Type/Action/Actor/scope/time/timeNano/status`）。

**[I] REST 的工程成本**：service 生命周期（systemd socket activation 或 appkeeper 自拉私有
socket）、API 版本探测、错误体兼容、stdcopy 解复用、`/attach` 的 hijack 语义、长连接/流式读取、
Unix socket 权限/TCP+TLS 认证。appkeeper 已有 HTTP/1.1 + 传输层（`client.rs`/`transport.rs`），
但**不要为了 Podman API 把控制面客户端改成通用 HTTP 库**；应新增独立的 Podman API 客户端。

**[R] REST 作为可选第二形态**：如果未来「稳定版本化契约」成为硬需求，或需要远程 Podman，
再引入；第一期不引入，避免多一个常驻服务与 systemd 依赖。

### 12.8 rootless 与平台边界

**[F] rootless 的身份与可见性**：

- rootless socket 默认 `unix://$XDG_RUNTIME_DIR/podman/podman.sock`；rootful 默认
  `unix:///run/podman/podman.sock`。
  （https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）
- 「Containers created by a non-root user are not visible to other users and are not seen or
  managed by Podman running as root.」
  （https://docs.podman.io/en/latest/markdown/podman.1.html）
- rootless 网络默认 pasta；overlayfs 在内核 <5.12.9 的 rootless 下不支持，推荐
  fuse-overlayfs；NFS 等分布式文件系统在 rootless 下不支持。
  （https://docs.podman.io/en/latest/markdown/podman.1.html、
  https://docs.podman.io/en/latest/markdown/podman-network.1.html）

**[E] 本机实测**：`podman info` 显示 `rootless=true`；rootless pasta 因 `/dev/net/tun`
缺失启动失败（`Failed to open() /dev/net/tun: No such device`）。这说明 rootless 网络不是
「必然可用」，部署前要做宿主机能力探测。

**[F] Windows / macOS**：

- Podman 只运行 Linux 容器；Windows/macOS 上 `podman machine` 是必需的 VM（Windows 默认
  WSL，Hyper-V 也可；macOS 默认 libkrun，applehv 可选）。
  （https://docs.podman.io/en/latest/markdown/podman-machine.1.html）
- `podman system service` **只在 Linux 上可用**；文档明确「not available when the Podman
  command runs on Windows/macOS or against a remote service」。
  （https://docs.podman.io/en/latest/markdown/podman-system-service.1.html）

**[I] 对 appkeeper 的直接影响**：

- appkeeper 以 **root 系统服务**运行 → 只能管 rootful Podman（`/run/podman/podman.sock`），
  **看不到普通用户的 rootless 容器**；appkeeper 的 `user`/`group`/`umask` 字段对容器进程
  不直接生效（需要 `--user`/`--userns`/`--uidmap`/`--gidmap` 映射）。
- appkeeper 以**登录用户**运行 → 只能管该用户的 rootless 容器；多用户需要每用户一个实例。
- **Windows 服务（LocalSystem）**默认不在交互用户会话内，访问用户的 `podman machine`/
  WSL 发行版会受会话与权限限制；Podman 也不支持 Windows 容器。
- **[R] 第一期把容器能力限定为 Linux 主机**；Windows/macOS 明确为「通过 Podman machine/
  远程 Linux 的非原生支持」或直接排除，不要承诺 Windows 容器。

### 12.9 Podman 关键事实表

| 维度 | 事实 | 来源 |
|---|---|---|
| 架构 | daemonless；容器由 conmon 持有；CLI 读数据库 | https://docs.podman.io/en/latest/markdown/podman.1.html |
| 退出码 | 125 Podman 自身 / 126 不可执行 / 127 找不到 / 否则容器退出码 | https://docs.podman.io/en/latest/markdown/podman.1.html |
| wait | 打印退出码到 stdout，Podman 自身 rc=0；多容器换行 | https://docs.podman.io/en/latest/markdown/podman-wait.1.html |
| 事件 | JSON Lines；journald/file；`none` 禁用；默认只新事件 | https://docs.podman.io/en/latest/markdown/podman-events.1.html |
| 日志 | 纯文本；batch 读取；无 `--format`；删除竞态 | https://docs.podman.io/en/latest/markdown/podman-logs.1.html |
| 重启 | `no/on-failure/always/unless-stopped`；stop/kill 后不生效；重启机依赖 podman-restart.service | https://docs.podman.io/en/latest/markdown/podman-run.1.html |
| 健康 | `--health-on-failure=none/kill/restart/stop`；不要与 `--restart` 组合 | https://docs.podman.io/en/latest/markdown/podman-run.1.html |
| REST | Docker v1.40 兼容 + Libpod；版本化但不拒绝不支持版本 | https://docs.podman.io/en/latest/markdown/podman-system-service.1.html |
| API 文档 | `_static/api.html` / `_static/swagger.yaml` | https://docs.podman.io/en/latest/_static/api.html |
| Go 库 | libpod 不稳定；稳定接口是 HTTP API + Go bindings | https://github.com/containers/podman/blob/main/libpod/doc.go |
| Go bindings | 需要 Podman service 运行 | https://pkg.go.dev/github.com/containers/podman/v5/pkg/bindings |
| Compose | `podman compose` 是外部 provider 的薄包装 | https://docs.podman.io/en/latest/markdown/podman-compose.1.html |
| Quadlet | 官方推荐的 systemd 声明式管理；`podman generate systemd` 已弃用 | https://docs.podman.io/en/latest/markdown/podman-generate-systemd.1.html |
| rootless | 跨用户不可见；pasta；overlayfs/fuse-overlayfs 限制 | https://docs.podman.io/en/latest/markdown/podman.1.html |
| Windows/macOS | 必须 VM；只跑 Linux 容器；REST service 不可用 | https://docs.podman.io/en/latest/markdown/podman-machine.1.html |

---

## 13. B. containerd 复核

### 13.1 重启策略：core 没有，插件有（第一轮结论需要纠正）

**[F] containerd 的定位**：

> "containerd is an industry-standard container runtime with an emphasis on simplicity,
> robustness, and portability. It is available as a daemon for Linux and Windows, which can
> manage the complete container lifecycle of its host system: image transfer and storage,
> container execution and supervision, low-level storage and network attachments, etc."
>
> "containerd is designed to be embedded into a larger system, rather than being used directly
> by developers or end-users."
>
> （https://github.com/containerd/containerd）

**[F] core 的容器元数据没有重启策略字段**：`CreateContainerRequest` 只有
`Container container = 1`；`UpdateContainerRequest` 只有 `Container` + `UpdateMask`。
（https://github.com/containerd/containerd/blob/main/api/services/containers/v1/containers.proto）

**[F] 但官方带一个 restart monitor 插件**：

- 插件注册：`Type: plugins.ContainerMonitorPlugin`，`ID: "restart"`，默认
  `Interval: 10s`，`Capabilities = []string{"no", "always", "on-failure", "unless-stopped"}`。
  （https://github.com/containerd/containerd/blob/main/plugins/restart/monitor.go）
- 策略解析：`NewPolicy` 支持 `no/always/on-failure[:max-retries]/unless-stopped`；
  `Reconcile` 根据 `containerd.io/restart.status`、`containerd.io/restart.policy`、
  `containerd.io/restart.count`、`containerd.io/restart.explicitly-stopped`、
  `containerd.io/restart.loguri` 标签决定是否重启。
  （https://github.com/containerd/containerd/blob/main/core/runtime/restart/restart.go）
- 该插件被 `cmd/containerd/builtins/builtins.go` 以 blank import 编译进 containerd 2.x；
  nerdctl 的 `--restart` 通过 `client.IntrospectionService().Plugins(ctx, "id==restart")`
  探测它，并把策略写成上述标签。
  （https://github.com/containerd/nerdctl/blob/main/pkg/cmd/container/run_restart.go）

**[E] `ctr` 没有 `--restart`**：`ctr run --help` 只有 `--rm/--detach/--log-uri/...`，没有
restart 选项；`ctr` 自述是「unsupported debug and administrative client ... not guaranteed to
be backward compatible or stable from release to release」。
（本机 `ctr --help`；https://github.com/containerd/containerd/blob/main/docs/getting-started.md）

**[I] 因此第一轮「containerd 没有重启策略」需要精确化为**：

- **core 生命周期没有**：containerd daemon 不会因为 task 退出就自动重建 task；task 退出后
  container 保持 stopped，直到客户端 `Start` 或 `Delete`。
- **官方插件有**：restart monitor 插件（默认编译进 2.x）会以固定 10s 间隔 reconcile 带
  `containerd.io/restart.policy` 标签的容器。它没有指数退避，只有固定间隔 + `on-failure`
  的最大重试计数。
- **冲突面**：如果 appkeeper 既保留自己的退避，又设置这些标签，就会出现双重重启（且退避
  语义不一致）。**appkeeper 不应设置这些标签**；使用 nerdctl 时传 `--restart=no`。

**[R] 不要在 containerd 上使用 restart 插件**：固定 10s、无 `startsecs`、无 appkeeper 的
`exit_codes`/`backoff` 语义；日志走 `loguri`（会改变日志所有权）。appkeeper 自己重启更可控。

### 13.2 task 生命周期、PID、退出状态、事件

**[F] Task API**（`api/services/tasks/v1/tasks.proto`）：

- `Create` / `Start` / `Delete` / `DeleteProcess` / `Get` / `List` / `Kill` / `Exec` /
  `ResizePty` / `CloseIO` / `Pause` / `Resume` / `ListPids` / `Checkpoint` / `Update` /
  `Metrics` / `Wait`。
- `CreateTaskRequest` 的 `stdin/stdout/stderr` 是 string（FIFO 路径）；`terminal` 控制 TTY。
- `WaitResponse { exit_status, exited_at }`；`DeleteResponse { id, pid, exit_status, exited_at }`。
- `KillRequest { container_id, exec_id, signal, all }`。
  （https://github.com/containerd/containerd/blob/main/api/services/tasks/v1/tasks.proto）

**[F] events**：`Events.Subscribe(SubscribeRequest) returns (stream Envelope)`；订阅默认跨
namespace，可用 `namespace==<ns>` 过滤。
（https://github.com/containerd/containerd/blob/main/api/services/events/v1/events.proto）

**[F] IO 是 FIFO + 客户端侧 cio**：`pkg/cio` 的 `openFifos` 用 `containerd/fifo` 打开
stdin（O_WRONLY）/stdout（O_RDONLY）/stderr（O_RDONLY）FIFO；`cio` 还支持 `binary` log URI
（`LogURIGenerator("binary", selfExe, args)`），nerdctl 就是用自己作为 log 二进制来落日志。
（https://github.com/containerd/containerd/blob/main/pkg/cio/io_unix.go、
https://github.com/containerd/containerd/blob/main/pkg/cio/io.go、
https://github.com/containerd/nerdctl/blob/main/pkg/cmd/container/create.go）

**[I] 对 appkeeper 的含义**：

- **没有 `logs` API**：日志不是 containerd 的核心对象；要么由 appkeeper 读 FIFO（并自己写
  文件/轮转），要么实现 containerd 的 `binary` log URI 协议（由 shim exec 一个日志二进制），
  要么用 nerdctl 的 `nerdctl logs`（它读自己的 log URI）。
- **没有 Docker 式 `wait` 的便利**：`Wait` 是 gRPC 流式/阻塞调用，Rust 侧要处理取消、重连、
  多 namespace。
- **PID**：`CreateTaskResponse.pid` / `ListPids` 给出 shim 视角的 PID；rootless 下还隔着
  user namespace。appkeeper 的 `Child::id()` 不适用。
- **退出状态**：`WaitResponse.exit_status` 是可靠的；但要先 `Start`，且 task 退出后 container
  仍在，直到 `Delete`。

### 13.3 网络 / 端口 / DNS / 卷：containerd 核心不提供

**[F] 官方安装说明**：getting-started 明确「Typically, you will have to install **runc** and
**CNI plugins**」；CNI 插件解压到 `/opt/cni/bin`；`ctr` 只是调试工具。
（https://github.com/containerd/containerd/blob/main/docs/getting-started.md）

**[F] nerdctl 的网络实现**：`nerdctl` 使用 CNI 插件；默认 Linux `bridge` 网络
`10.4.0.0/24`，插件链 `bridge + portmap + firewall + tuning`；**端口发布靠 `portmap` CNI
插件**；macvlan/ipvlan 也支持。
（https://github.com/containerd/nerdctl/blob/main/docs/cni.md）

**[F] 容器名解析**：nerdctl 有 `pkg/dnsutil` 与 `pkg/dnsutil/hostsstore`，通过管理
`/etc/hosts` 实现容器名解析；**containerd core 没有 Docker 式 embedded DNS**。
（https://github.com/containerd/nerdctl/tree/main/pkg/dnsutil）

**[F] 卷**：`nerdctl volume create/ls/inspect/rm/prune` 已实现；`--driver`/`--opt` 未实现。
（https://github.com/containerd/nerdctl/blob/main/docs/command-reference.md）

**[F] namespace 是管理构造，不是安全边界**：

> "It is important to note that namespaces, as implemented, is an administrative construct that
> is not meant to be used as a security feature. It is trivial for clients to switch namespaces."
>
> （https://github.com/containerd/containerd/blob/main/docs/namespaces.md）

**[I] 结论**：containerd 核心只提供「执行 + 镜像/快照 + 底层挂接」；**bridge 网络、端口发布、
容器名 DNS、管理卷**都不在核心，属于 nerdctl + CNI 的职责。若 appkeeper 选 containerd 而不用
nerdctl，就要自己实现这些；若用 nerdctl，就多一个 CLI 适配层（且 nerdctl 没有自己的 API）。

### 13.4 镜像 / 存储 / 构建

**[F] 镜像与存储**：containerd 管理 content store + snapshotter（overlayfs/btrfs 等）；
`docs/features.md` 说明「containerd allows you to use overlay or snapshot filesystems」，
并提供 distribution 客户端示例。
（https://github.com/containerd/containerd/blob/main/docs/features.md）

**[F] Transfer service（官方）**：单个 `Transfer` RPC，支持 Registry→Image Store（pull）、
Image Store→Registry（push）、Archive→Image Store（import）、Image Store→Archive（export）、
Image Store→Image Store（tag）；本地实现版本 1.7。
（https://github.com/containerd/containerd/blob/main/docs/transfer.md）

**[I] 对 Rust 的意义**：如果选 containerd，**不要自己实现 OCI distribution**；用 Transfer
service 做 pull/push，registry 认证走 containerd 的 `hosts.toml`。这是 containerd 相比
「裸 task API」唯一能省掉的大块工作。

**[F] 构建**：containerd 核心不做 build；nerdctl `build` 依赖 BuildKit daemon（可选组件）。
（https://github.com/containerd/nerdctl）

### 13.5 rootless 与 Windows

**[F] rootless**：非 root 用 `user_namespaces(7)` 运行 containerd，推荐 RootlessKit 与
`containerd-rootless-setuptool.sh install`；`overlayfs` snapshotter 在内核 5.11 之前
（Ubuntu/Debian 内核除外）不能在 user namespace 内工作，4.18+ 可用 `fuse-overlayfs` 替代；
启用 cgroup 需要 cgroup v2 + systemd。
（https://github.com/containerd/containerd/blob/main/docs/rootless.md）

**[F] Windows**：containerd 有 Windows daemon；默认 gRPC 地址是命名管道
`\\.\pipe\containerd-containerd`（`defaults/defaults_windows.go`）。
（https://github.com/containerd/containerd/blob/main/defaults/defaults_windows.go）

**[I] Rust 侧成本**：tonic 默认只提供 TCP/Unix socket connector；Windows 命名管道需要自己
实现 `tower::Service` connector（`tokio::net::windows::named_pipe` + hyper IO 适配），
这不是「零成本」。Windows 容器还需要 Windows 内核/镜像生态，与 Linux 容器是两套测试矩阵。

### 13.6 nerdctl / BuildKit：哪些是必需，哪些是可选

| 组件 | 是否必需 | 说明 |
|---|---|---|
| containerd daemon | **必需** | 核心运行时/API |
| runc 或 crun | **必需** | OCI runtime；getting-started 要求单独安装 |
| CNI plugins（bridge/portmap/firewall/tuning） | **用 nerdctl 网络时必需** | 不装只能用 `none`/`host`；端口发布依赖 `portmap` |
| nerdctl | **实际必需（除非自研管理层）** | Docker 兼容 CLI；提供 run/logs/volume/network/compose 等 |
| BuildKit | 可选 | 只在 `nerdctl build` 时需要 |
| RootlessKit | 可选 | rootless 时需要 |
| containerd-rootless-setuptool | 可选 | rootless 安装便利脚本 |
| nerdctl compose | 可选 | 进程内 Compose 实现（不是外部 provider） |
| 其他 snapshotter（stargz/nydus/overlaybd 等） | 可选 | 按需 |
| cosign/notation | 可选 | 镜像签名验证 |

**[F] nerdctl 的定位**：「a Docker-compatible CLI for containerd」「nerdctl is a **non-core**
sub-project of containerd」；CNI plugins 是 `nerdctl run` 的依赖；BuildKit 是 `nerdctl build`
的可选依赖；RootlessKit 是 rootless 的可选依赖。
（https://github.com/containerd/nerdctl）

### 13.7 containerd 作为 appkeeper 后端的完整度差距

**[I] 如果只接 containerd core，appkeeper 必须补以下组件/能力（等价于重写 nerdctl 的一部分）**：

1. **网络**：CNI 插件安装/配置、bridge 网络、网络 namespace、IPAM、防火墙隔离。
2. **端口发布**：CNI `portmap`（rootless 还需要 RootlessKit/pasta 或 slirp4netns）。
3. **容器名 DNS**：Docker 式 embedded DNS 不存在；需要 hosts 管理或自建 DNS。
4. **管理卷**：volume 元数据/生命周期/驱动（containerd 只有 snapshot）。
5. **日志**：FIFO 读取 + 文件/轮转，或实现 containerd `binary` log URI 协议。
6. **健康检查**：core 没有；nerdctl 的 healthcheck 依赖 systemd timer 且不支持 rootless。
7. **Compose/depends_on**：containerd 没有；nerdctl compose 是另一个 CLI。
8. **镜像 pull**：Transfer service 或自研 distribution；registry 认证。
9. **rootless 安装**：RootlessKit + user namespace + cgroup v2 + overlayfs 限制。
10. **Windows**：命名管道 connector + Windows 容器生态。
11. **重启**：不要用 restart 插件；appkeeper 自己管。
12. **Rust 客户端**：gRPC/protobuf、FIFO/cio、Transfer、namespace/lease/GC 语义。

**[I] 结论**：containerd 的「daemon + gRPC」看起来比 Podman CLI 更「工程化」，但它是**运行时
内核**，不是**管理工具**。appkeeper 选它 = 自己承担 nerdctl 的职责；除非 appkeeper 的目标就是
成为 Kubernetes 类平台，否则第一期不划算。

---

## 14. C. Rust 集成

### 14.1 containerd 的 Rust 客户端

**[F] `containerd-client` 0.9.0**：

- 发布：2026-04-15（lib.rs；crates.io 同版本）。
- 仓库：https://github.com/containerd/rust-extensions（containerd GitHub org，版权
  「The containerd Authors」；README 自述「A collection of Rust crates to extend containerd」）。
- 依赖：`tonic` + `prost` + `prost-types` + `tonic-prost` + `hyper-util` + `tokio`；
  `build.rs` 用 `tonic-prost-build`，**构建时需要 `protoc`**（README 明确要求先装 protoc）。
- 覆盖：build.rs 生成 containers/content/diff/events/images/introspection/leases/namespaces/
  sandbox/snapshots/streaming/tasks/transfer/version 等 protobuf 服务。
  （https://github.com/containerd/rust-extensions、
  https://github.com/containerd/rust-extensions/blob/main/crates/client/Cargo.toml、
  https://github.com/containerd/rust-extensions/blob/main/crates/client/build.rs）

**[F] 没有官方 Rust SDK**：containerd 官方文档/README 只承诺 Go client
（`github.com/containerd/containerd/v2/client`）与 `ctr`（调试用）。`rust-extensions` 在
containerd org 下，但**没有发布兼容性矩阵**（哪个 crate 版本对应哪个 containerd 版本）。
（https://pkg.go.dev/github.com/containerd/containerd/v2/client）

**[I] 成本清单**：

- tonic/prost 代码生成（`protoc` 进构建链；CI/交叉编译要装 protoc）；
- gRPC 连接（Unix socket 用 `connect_with_connector`；Windows npipe 要自己写 connector）；
- FIFO/cio（task stdio）与 `binary` log URI；
- Transfer service（pull/push）；
- namespace/lease/GC 语义；
- 错误映射（`google.rpc.Status` / gRPC status code）；
- 版本兼容（0.x crate，无兼容矩阵；升级 containerd 可能要求升级 crate）。

**[R] 不要未经核实就承诺 `containerd-client` 的版本**；如果实施，锁定 `0.9.0` 并在 CI 跑
「connect → version → pull → create task → start → wait → logs → delete」的契约测试。

### 14.2 Podman 的 Rust 客户端

**[F] 官方只有 Go**：libpod Go 库不稳定；稳定接口是 HTTP API（semver）+ Go bindings；
Go bindings 需要 service。**没有官方 C ABI**。
（https://github.com/containers/podman/blob/main/libpod/doc.go、
https://pkg.go.dev/github.com/containers/podman/v5/pkg/bindings）

**[F] 第三方 `podman-api` crate 落后**：0.11.0（2026-02-13）自述目标 libpod API **v4.5.1**；
本轮 Podman 6.2.1。不能假设它能覆盖新字段/新端点。
（https://lib.rs/crates/podman-api）

**[I] 两条路径的成本**：

| 路径 | 成本 | 风险 |
|---|---|---|
| CLI 子进程 | 进程管理、参数构造、JSON 解析、退出码/事件语义 | 版本漂移、无正式契约、`next-exit` 这类实现差异 |
| REST 客户端 | HTTP over unix socket、stdcopy 解复用、流式 logs/events、错误体、service 生命周期 | 多一个常驻服务；版本协商宽松；无 C ABI |
| cgo 包 Go bindings | Go runtime + cgo + 交叉编译 + 仍需要 service | 成本最高、收益最低 |

**[R] 第一期选 CLI；第二期若有稳定契约需求再选 REST；不做 cgo。**

### 14.3 方案对比表

| 集成面 | 官方性 | 维护/版本 | Rust 成本 | 适合度 |
|---|---|---|---|---|
| Podman CLI | 官方 CLI；机器可读输出有文档，但无稳定性承诺 | 版本随 Podman 发布；需 pin + 契约测试 | 低（`std::process` + JSON） | **高（第一期）** |
| Podman REST | 官方稳定接口（HTTP API semver） | 需 `podman system service`；API 版本宽松 | 中（HTTP + stdcopy + service） | 中（可选） |
| Podman cgo/Go bindings | 官方 Go bindings，但需 service | Go module 与 Podman 耦合 | 高 | 低（不推荐） |
| containerd + containerd-client | containerd org 的 Rust crate（0.x） | 无兼容矩阵；protoc/gRPC | 高 | 低（非第一期） |
| containerd + nerdctl CLI | 官方 non-core CLI | 两个工具 + CNI + 可选 BuildKit | 中高 | 中低（仅 Windows 容器/平台化） |

---

## 15. D. 在 appkeeper 保留编排语义时的贴合度

### 15.1 约束回顾

appkeeper 必须保留：

- `restart` 四档（`no/on-failure/always/unless-stopped`）+ 指数退避 + `exit_codes`；
- `startsecs`/`startretries`/`stop_timeout`；
- `depends_on`（跨应用、成环拒绝）+ `priority` 排序；
- 健康检查三型 + `restart_on_unhealthy`；
- stdout/stderr 落盘 + 环形缓冲 + 轮转；
- 7 态状态机 + 控制面/Web UI 投影；
- 用户停止记录（`unless-stopped` 的语义）。

**这意味着运行时的 restart policy 必须关闭，日志/健康/退避的事实源必须在 appkeeper。**

### 15.2 对比

| 维度 | Podman CLI（推荐） | Podman REST | containerd（+ nerdctl） |
|---|---|---|---|
| 需要常驻服务 | **否**（daemonless；CLI 读数据库） | 是（`podman system service`） | 是（containerd daemon） |
| appkeeper 保留 restart/backoff | **是**（`--restart=no`） | 是 | 是（不设 restart 标签） |
| 退出码可靠来源 | `podman wait` / `inspect` | `/wait`（两种格式） | `WaitResponse.exit_status` |
| 事件 | `podman events` JSON Lines（journald/file） | `/events` Docker envelope | `Events.Subscribe` |
| 日志 | `podman logs`（文本）→ appkeeper pump | `/logs` stdcopy → appkeeper pump | FIFO/cio → appkeeper 自实现 |
| 健康检查 | Podman healthcheck（但 appkeeper 应禁用自动动作） | 同左 | core 无；nerdctl 用 systemd timer |
| 网络/端口/DNS | **完整**（Netavark/pasta/aardvark-dns） | 同左 | **需 CNI + portmap + hosts** |
| 管理卷 | **`podman volume`** | 同左 | 需 nerdctl volume |
| 镜像 pull | `podman pull` | `/images/...` | Transfer service |
| rootless | 支持（有约束） | 支持（有 service） | RootlessKit（有约束） |
| Windows | 通过 machine/remote（非原生） | service 不可用 | Windows 容器（npipe） |
| Rust 成本 | 低 | 中 | 高 |
| 双重重启风险 | **低**（不设 --restart） | 低 | **中**（restart 插件标签） |
| 适合 appkeeper | **高** | 中 | 低 |

### 15.3 推荐

**[R] 推荐 1（第一期）：Podman CLI + 分离容器 + appkeeper 自管 reconcile。**

具体契约：

1. **容器身份**：`--name ak-<app>-<program>`；标签 `io.appkeeper.app`、`io.appkeeper.program`、
   `io.appkeeper.spec-hash`；不使用随机名。
2. **创建/启动**：`podman create`（或 `podman run -d`）+ `podman start`；`--restart=no`；
   `--health-on-failure=none`；`--rm` 关闭。
3. **退出检测**：`podman wait <name>` 作为受监督的 helper 子进程（默认 condition=`stopped`），
   读取 stdout 退出码；辅以 `podman inspect .State.ExitCode` 对账；事件仅用于推送/观测。
4. **日志**：`podman logs -f <name>` 作为 helper 子进程 → 现有 pump/轮转；在日志消费完之前
   不 `podman rm`。
5. **停止**：`podman stop --time <stop_timeout>` → 超时后 `podman rm -f`；不依赖 `killpg`
   （它只能杀 Podman 客户端，杀不到容器）。
6. **重启/退避**：appkeeper 状态机决定；`podman start`（同 spec）或 `podman rm -f` + 重建
   （spec 变化）。
7. **启动对账**：`podman ps -a --filter label=io.appkeeper.app=<app> --format json` +
   `inspect`；处理 running/exited/missing 三类 drift；清理无主容器。
8. **健康**：appkeeper 自己的 `http/tcp/exec` 探测；不使用 Podman 的自动健康动作。
9. **PID/展示**：`inspect .State.Pid` 作为展示 PID；不要直接向容器 PID 发信号。
10. **版本探测**：`podman version --format json` + `podman info --format json`；锁定测试过的
    Podman 主版本；`podman wait --condition=next-exit` 不使用（6.2.1 不可用）。

**[R] 推荐 2（可选）：Podman REST。** 仅当「稳定版本化契约」或「远程 Podman」成为硬需求时
引入；service 可用 systemd socket activation，也可由 appkeeper 在私有 socket 上拉起。使用
Docker-compat 的 `/wait`（JSON）与 `/logs`（stdcopy），或 libpod 的原生端点；必须做
capability probe，不能按版本前缀假设行为。

**[R] 推荐 3（非第一期）：containerd。** 如果产品必须支持 Windows 容器，或明确要成为
K8s 级平台，再考虑；届时第一期范围必须收窄（见 §15.4）。

### 15.4 如果选 containerd：第一期必须缩小/补齐的范围

**必须缩小的功能**（否则第一期做不完）：

- 只支持 **Linux 单机**；Windows 容器延后。
- 网络只支持 `none`/`host`，或只支持**一个** CNI bridge 网络；不做多网络/overlay/macvlan。
- 端口发布只支持 CNI `portmap` 的单机端口；不做 NAT 规则管理/防火墙编排。
- 容器名 DNS 只做 `--add-host`/hosts 文件；不自建 DNS。
- 卷只支持 **bind mount**；管理卷（volume）延后。
- 健康检查只做 appkeeper 自己的 `http/tcp/exec` 探测；不使用 nerdctl 的 systemd timer。
- 日志只支持 appkeeper 自己读 FIFO 并写文件/轮转；不实现 containerd `binary` log URI。
- 镜像只支持 **pull**（Transfer service）；不做 build（BuildKit 延后）。
- 重启只用 appkeeper；不使用 restart 插件；不设置 `containerd.io/restart.*` 标签。
- Compose 只支持 appkeeper 自己的 TOML；不解析 `docker-compose.yml`。
- 不做 checkpoint/restore、secrets、configs、profiles、deploy、swarm。

**必须补齐的组件**（如果不用 nerdctl）：

- CNI 插件与配置（bridge/portmap/firewall/tuning）；
- 镜像 pull（Transfer service）与 registry 认证（hosts.toml）；
- FIFO/cio 与日志落盘/轮转；
- 容器名解析（hosts）；
- 管理卷（若需要）；
- rootless 安装（RootlessKit + cgroup v2 + overlayfs/fuse-overlayfs）；
- Rust 客户端（containerd-client 0.9.0 + tonic/prost + protoc + npipe connector）。

**如果直接用 nerdctl**：等于接受「第二个 CLI 适配层 + CNI + 可选 BuildKit」，其复杂度
**高于** Podman CLI；除非 Windows 容器是硬需求，否则没有理由。

### 15.5 两个必须说清的澄清

**[F] 「Podman 无 central daemon」≠「Podman API 无服务」。**

- Podman 的日常运行没有中央 daemon：容器由 conmon 持有，`podman` CLI 读数据库。
- 但 **REST API 需要一个监听服务**：`podman system service`（通常 systemd socket activation，
  空闲 5s 退出；`--time 0` 不退出；只支持一个 socket）。rootless socket 在
  `$XDG_RUNTIME_DIR/podman/podman.sock`，rootful 在 `/run/podman/podman.sock`。
- 因此「选 Podman = 不需要服务」只对 **本地 CLI** 成立；选 **Podman REST** 仍然有服务/权限/
  生命周期问题。

**[F] 「containerd 有 daemon」≠「一定与 appkeeper 自动重启冲突」。**

- containerd core 不会因为 task 退出就自动重启；task 退出后 container 保持 stopped。
- 自动重启来自**可选的 restart monitor 插件**（默认编译进 2.x），由 `containerd.io/restart.*`
  标签驱动；appkeeper 不设置这些标签就没有双重重启。
- 但如果你用 nerdctl 的 `--restart`，就会设置这些标签；此时必须传 `--restart=no`，否则
  nerdctl/containerd 的固定 10s reconcile 会与 appkeeper 的指数退避竞争。

---

## 16. 风险与未决问题（第二轮）

1. **CLI 契约漂移**：Podman 的 JSON 字段/事件/退出码没有正式稳定性承诺；`podman rm`/
   `container exists` 已偏离 125 约定；`wait --condition=next-exit` 在 6.2.1 不可用。
   → 必须 pin 版本 + 契约测试 + 容忍未知字段。
2. **`--rm` 竞态**：detached + `--rm` 会在 appkeeper 读到退出码之前删除容器；实测退出码丢失。
   → 默认关闭 `--rm`，由 appkeeper 在消费退出码/日志后 `rm`。
3. **事件丢失**：`podman events` 默认只显示新事件；`events_logger=none` 完全禁用；journald
   轮转/容器删除会丢历史。→ 事件只做观测，退出码以 `wait/inspect` 为准。
4. **SIGKILL/孤儿**：SIGKILL Podman 客户端不会停止容器；appkeeper 必须显式 `podman stop/rm`
   并在启动时对账 orphan。→ 新增「容器停止/清理」与「启动对账」路径。
5. **双重重启**：Podman `--restart` / `--health-on-failure=restart`、containerd restart 插件、
   systemd/Quadlet 都可能成为第二个重启执行者。→ 一律关闭，appkeeper 是唯一执行者。
6. **rootless 身份边界**：系统 appkeeper 看不到用户 rootless 容器；`user/group/umask` 对容器
   不直接生效；pasta 依赖 `/dev/net/tun`（本机实测失败）。→ 明确部署模型（rootful vs 每用户）。
7. **Windows/macOS 非原生**：Podman 只跑 Linux 容器；REST service 在本机不可用；Windows 服务
   可能访问不到用户的 machine/WSL。→ 第一期 Linux-only，或明确「远程/VM」支持级别。
8. **网络/端口/DNS 的 rootless 差异**：pasta/slirp4netns、overlayfs、NFS、cgroup v2、<1024
   端口、iptables/nftables、SELinux/AppArmor 都是平台相关；不能假设 rootless=rootful。
9. **日志所有权**：Podman 默认 journald，`podman logs` 是 batch 读取且与删除有竞态；appkeeper
   的 pump/轮转不能原样假设「日志文件由自己写」。→ 明确日志源与轮转归属。
10. **健康语义**：Podman healthcheck 与 appkeeper 的 `start_period/retries/restart_on_unhealthy`
    接近但不等价；containerd core 没有。→ 以 appkeeper 探测为准，禁用运行时自动动作。
11. **Podman API 版本宽松**：`/v99.0.0` 也返回 200；Docker-compat 错误体是 libpod 格式；
    logs 是 stdcopy。→ 必须 capability probe + 专用解析。
12. **Podman 第三方 Rust crate 过时**：`podman-api` 0.11.0 目标 libpod v4.5.1，落后 6.2.1
    两个大版本。→ 不要依赖。
13. **containerd restart 插件**：固定 10s、无退避、会改日志 URI；若误用会破坏 appkeeper 语义。
14. **containerd 完整度**：网络/端口/DNS/卷/日志/健康/Compose 都要补；等于重写 nerdctl。
15. **containerd-client 0.x**：无兼容矩阵、protoc 构建依赖、npipe/FIFO/cio 成本；升级 containerd
    可能需要升级 crate。
16. **镜像供应链**：pull policy、digest、私有 registry 凭据、离线导入；appkeeper 目前没有镜像
    概念，必须新增配置模型。
17. **命名/CLI 冲突**：`ak compose up` 已用于原生程序声明式启动；容器 Compose 需要新子命令/
    文件语义（第一轮 §8.8 仍然有效）。
18. **配置兼容**：`AppRaw`/`ProgramRaw` 的 `deny_unknown_fields` 要求新增容器字段必须显式建模
    （第一轮 §8.9 仍然有效）。
19. **测试矩阵**：CI 是否允许 Podman rootless/rootful、containerd、CNI、WSL、Windows 容器；
    e2e 需要覆盖「无 runtime」「runtime 不可用」「orphan 容器」「Podman 版本不支持」等失败路径。
20. **性能**：每次 `podman` 调用都是新进程（CLI 模式）；大量程序/高频重启时的进程开销、并发
    锁、数据库争用需要基准（现有 `appkeeper-bench` 可扩展容器场景）。

---

## 17. 实施前必须复核的清单

- [ ] 目标发行版的 Podman 版本（5.x vs 6.x）与 JSON/事件/`wait --condition` 行为；
- [ ] 目标发行版的 containerd 版本与 restart 插件是否编译/启用；
- [ ] rootless 网络（pasta/slirp4netns）在目标宿主机的可用性；`/dev/net/tun`、cgroup v2、
      overlayfs/fuse-overlayfs、SELinux/AppArmor；
- [ ] Podman 的 log driver（journald vs k8s-file）与 `podman logs` 的保留/轮转行为；
- [ ] Podman REST 的 API 版本（`Api-Version`/`Libpod-Api-Version`/`MinAPIVersion`）与
      Docker-compat 错误体/stdcopy 细节；
- [ ] containerd 的 Transfer service 是否启用、registry 认证（hosts.toml）配置；
- [ ] Windows：命名管道 connector、Windows 容器镜像、服务会话权限；
- [ ] `containerd-client` 0.9.0 与目标 containerd 的兼容性（契约测试）；
- [ ] 容器停止/清理/孤儿对账的幂等性与崩溃恢复；
- [ ] `appkeeper-bench` 是否能把容器场景纳入（启动延迟、重启退避、日志吞吐）。

---

## 18. 来源索引（第二轮追加）

**Podman（官方）**

- https://docs.podman.io/en/latest/markdown/podman.1.html（daemonless、退出码、rootless 可见性、Quadlet）
- https://docs.podman.io/en/latest/markdown/podman-run.1.html（`--restart`、`--detach`、`--replace`、log driver、health）
- https://docs.podman.io/en/latest/markdown/podman-create.1.html（create 语义）
- https://docs.podman.io/en/latest/markdown/podman-start.1.html（start 幂等）
- https://docs.podman.io/en/latest/markdown/podman-wait.1.html（退出码、condition、多容器）
- https://docs.podman.io/en/latest/markdown/podman-stop.1.html（stop/timeout）
- https://docs.podman.io/en/latest/markdown/podman-rm.1.html（rm 语义）
- https://docs.podman.io/en/latest/markdown/podman-inspect.1.html（JSON/模板）
- https://docs.podman.io/en/latest/markdown/podman-ps.1.html（JSON 字段）
- https://docs.podman.io/en/latest/markdown/podman-logs.1.html（batch/竞态/无 --format）
- https://docs.podman.io/en/latest/markdown/podman-events.1.html（JSON Lines、journald/file/none）
- https://docs.podman.io/en/latest/markdown/podman-system-service.1.html（REST、版本、权限、socket 路径）
- https://docs.podman.io/en/latest/markdown/podman-generate-systemd.1.html（已弃用、Quadlet）
- https://docs.podman.io/en/latest/markdown/podman-compose.1.html（薄包装）
- https://docs.podman.io/en/latest/markdown/podman-machine.1.html（Windows/macOS VM）
- https://docs.podman.io/en/latest/markdown/podman-network.1.html（Netavark/pasta）
- https://docs.podman.io/en/latest/markdown/podman-volume.1.html（卷）
- https://docs.podman.io/en/latest/_static/api.html（API 参考）
- https://docs.podman.io/en/latest/_static/swagger.yaml（OpenAPI）
- https://github.com/containers/podman/blob/main/libpod/doc.go（libpod 不稳定、稳定接口是 HTTP API）
- https://github.com/containers/podman/blob/main/pkg/bindings（Go bindings）
- https://pkg.go.dev/github.com/containers/podman/v5/pkg/bindings（bindings 需要 service）

**Podman（第三方 Rust，仅作风险参考）**

- https://github.com/vv9k/podman-api-rs
- https://lib.rs/crates/podman-api（0.11.0，目标 libpod v4.5.1）

**containerd（官方源码/文档）**

- https://github.com/containerd/containerd（README：daemon Linux/Windows、embedded）
- https://github.com/containerd/containerd/blob/main/docs/getting-started.md（runc/CNI 单独安装、ctr 仅调试）
- https://github.com/containerd/containerd/blob/main/docs/ops.md（systemd、root/state、namespace）
- https://github.com/containerd/containerd/blob/main/docs/namespaces.md（namespace 非安全边界）
- https://github.com/containerd/containerd/blob/main/docs/rootless.md（RootlessKit、overlayfs、cgroup v2）
- https://github.com/containerd/containerd/blob/main/docs/features.md（content store/snapshotter）
- https://github.com/containerd/containerd/blob/main/docs/transfer.md（Transfer service）
- https://github.com/containerd/containerd/blob/main/api/services/tasks/v1/tasks.proto（Task API、FIFO、exit_status）
- https://github.com/containerd/containerd/blob/main/api/services/events/v1/events.proto（事件流）
- https://github.com/containerd/containerd/blob/main/api/services/containers/v1/containers.proto（无 restart 字段）
- https://github.com/containerd/containerd/blob/main/plugins/restart/monitor.go（restart 插件、10s、标签、capabilities）
- https://github.com/containerd/containerd/blob/main/core/runtime/restart/restart.go（策略解析/Reconcile）
- https://github.com/containerd/containerd/blob/main/pkg/cio/io.go（cio/log URI）
- https://github.com/containerd/containerd/blob/main/pkg/cio/io_unix.go（FIFO）
- https://github.com/containerd/containerd/blob/main/defaults/defaults_windows.go（Windows npipe）
- https://pkg.go.dev/github.com/containerd/containerd/v2/client（官方 Go client）

**nerdctl / Rust 扩展（官方 non-core）**

- https://github.com/containerd/nerdctl（Docker-compatible CLI、non-core、组件依赖）
- https://github.com/containerd/nerdctl/blob/main/docs/cni.md（CNI、portmap、bridge）
- https://github.com/containerd/nerdctl/blob/main/docs/healthchecks.md（systemd timer、非 rootless）
- https://github.com/containerd/nerdctl/blob/main/docs/compose.md（进程内 Compose）
- https://github.com/containerd/nerdctl/blob/main/docs/rootless.md（RootlessKit）
- https://github.com/containerd/nerdctl/blob/main/pkg/cmd/container/run_restart.go（restart 插件探测/标签）
- https://github.com/containerd/nerdctl/blob/main/pkg/cmd/container/create.go（binary log URI）
- https://github.com/containerd/nerdctl/tree/main/pkg/dnsutil（hosts 解析）
- https://github.com/containerd/nerdctl/blob/main/docs/command-reference.md（volume/network/health 语义）
- https://github.com/containerd/rust-extensions（Rust crates）
- https://github.com/containerd/rust-extensions/blob/main/crates/client/Cargo.toml（containerd-client 0.9.0）
- https://github.com/containerd/rust-extensions/blob/main/crates/client/build.rs（protoc/服务覆盖）
- https://crates.io/crates/containerd-client

**本轮对照（不作为选型依据）**

- https://docs.docker.com/（Docker 29.10.1 仅用于对照；第一轮 §2、§3.1 的事实仍可参考）

---

# 第三轮追加（2026-11-29）：Rust 生态核查、三条路线评估与最终路线

> 本轮不覆盖前两轮原文。前两轮的结论在本轮被重新评估：第一轮「Docker 默认后端」已被用户
> 否决；第二轮「Podman CLI 第一期」在本轮被**推翻**（理由见 §22.3，核心是 CLI 无法分离
> stdout/stderr、没有 `LogPath`、每次调用起进程）。本轮也只做研究与评估，不改业务代码、
> 不改 `openspec/specs`、不创建 change。
>
> **已锁定、不再讨论的需求**（用户口径）：
>
> 1. 单机 Compose 风格容器编排，不做多机调度。
> 2. 延续 appkeeper 原生 TOML（`[program.x] image = ...`），不解析 `docker-compose.yml`；
>    `image` 与 `command` 互斥；同一 app 内原生程序与容器可混合，共用
>    depends_on/priority/restart/health/日志/apply/WebUI。
> 3. 首期仅 Linux；不支持本地 build（只用现成镜像）。
> 4. **appkeeper 是唯一的重启/退避/依赖决策者**，运行时 restart policy 必须关闭。
> 5. Docker 已被否决。
> 6. 倾向 Podman REST + 按需 `systemctl --user start podman.socket`（只 start，不 enable、不安装）。
> 7. 待确认提议：**容器即一次性实例**——stop 或崩溃后读取退出码、消费完日志即删除容器，
>    下次启动按当前 spec 新建。
>
> 标记沿用：[F] 官方事实（附 URL）、[E] 本机实测、[I] 推断/工程判断、[R] 推荐。
> 本轮 [E] 环境：Linux x86_64、uid 1000、Podman 6.2.1（rootless、runc 1.5.3、conmon 2.2.1）、
> systemd user units（`/usr/lib/systemd/{user,system}/podman.{socket,service}`）。版本号只代表
> 本机，实施前须按目标发行版复核（§27）。

## 19. 本轮结论速览

**[R] 最终推荐：路线 A（Podman REST）+ 一次性容器实例（create → start → wait → logs →
inspect → delete），不启用任何运行时重启策略。**

1. **[R] Rust 生态不存在可替代 Podman 的成熟方案。** 有 OCI runtime（youki）、
   monitor（conmon-rs）、网络插件二进制（netavark/aardvark-dns）、客户端（bollard 等）、
   规格库（oci-spec/oci-client），但**没有一个同时覆盖镜像拉取、网络、卷、生命周期、事件流
   与稳定 API 的可嵌入引擎**；唯一接近「全栈」的 Rust 项目 rk8s 自述 WIP、不可用于生产，
   且是 K8s 形态而不是 Compose 形态（§21）。
2. **[R] 在 A/B/C 中选 A。** REST 是本轮唯一同时满足「stdout/stderr 可分离」「退出码有时间线
   可靠的来源」「日志尾部可验证不丢」「appkeeper 独占重启决策」的集成面；B 的「无服务依赖」
   优势可以用 A2（appkeeper 自拉私有 service）抵消，A 的「常驻服务」担忧在实测中被
   socket activation + 5 秒空闲退出化解（§22.5、§23）。
3. **[R] 一次性实例在 REST 下可行，且比 CLI 更干净**：`wait` 提供退出码、`logs?follow=1`
   提供完整日志（含末行无换行的尾部）、`DELETE` 做清理。但 `wait` 有四个必须显式防住的
   陷阱（§23.3），日志有两条必须遵守的纪律（k8s-file + 不设小的 `max-size`，§23.4）。
4. **[R] 首期必须砍掉**：命名卷、自定义网络/IPAM、registry 认证 UI、`entrypoint` 覆盖、
   容器内 `user/group/umask`、build、profiles/secrets/configs/deploy、Windows/macOS、
   appkeeper 重启后的「原地重启」语义（一次性实例没有原地重启）。完整清单见 §25.2。
5. **[I] 最大的架构工作量不在 HTTP 客户端，而在 `program.rs` 的 7 态状态机与 `Child` 的耦合。**
   容器没有 `Child`：退出事件来自 `wait` 流，PID 来自 inspect，停止只能走 API。必须先把
   「退出源」抽象出来，否则会复制出第二套状态机（§24）。

## 20. 本轮验证方法

- **[E] 独立 socket**：`podman system service --time 0 unix:///tmp/ak-probe/podman.sock`，
  全部请求用 `curl --unix-socket`；日志帧用 Python 按 8 字节头解复用后逐字节比对。
- **[E] 覆盖的端点**：`/_ping`、`/v1.44/*` 与 `/v4.0.0/libpod/*` 的
  `containers/{create,start,wait,logs,inspect,json,delete,stop,kill,exec}`、
  `images/{inspect,create}`、`volumes/*`、`networks/*`、`events?stream=true`。
- **[E] 覆盖的场景**：快速退出、无换行尾行、2000 行突发、journald vs k8s-file、
  `--rm`/AutoRemove、创建后未启动即 `wait`、等待中强删、等待中停 service、日志轮转、
  `stop` 超时、`Init=true`、host/bridge 网络。
- **[E] 本机限制**：rootless 默认网络（pasta）因 `/dev/net/tun` 缺失而失败
  （`Failed to open() /dev/net/tun: No such device`），因此网络用例只用 `none` 与 `host`；
  bridge 的**创建**成功、**启动**失败。这本身说明 rootless 网络不是「装上就能用」。
- **[E] 环境清理说明**：本轮开始前本机残留了第二轮测试留下的 exited 容器（`ak1`、`ak2`、
  `akrun`、`akterm` 等），已一并删除；本轮自建容器/网络/临时 socket 已全部清理，
  `podman.socket` 保持 inactive。

## 21. Rust 生态核查（任务 1）

### 21.1 先分清层：缺的到底是哪一层

| 层 | 职责 | Rust 侧现状 |
|---|---|---|
| OCI runtime | 消费 OCI bundle（rootfs + config.json），创建 namespace/cgroup 并 exec | **youki**（成熟、活跃）；`libcontainer` crate 0.8.0 |
| monitor | 持有容器 stdio、转发日志、上报退出码、attach/exec | **conmon-rs**（面向 CRI-O 的 pod 级 monitor） |
| 镜像分发 | registry 协议、认证、manifest/layer 下载 | **oci-client**（oras 维护）、`oci-spec` |
| 镜像/层存储 | content store、overlay/fuse-overlayfs、GC | **无 Rust 实现**（对应 Go 的 containers/storage） |
| 网络 | bridge/veth/IPAM/NAT/端口发布/DNS | **netavark + aardvark-dns**（Rust，但都是**独立二进制插件**） |
| 卷 | 命名卷元数据/生命周期 | 无独立 Rust 实现（Podman 内建） |
| 引擎/API | 上述全部 + 生命周期 + 事件 + HTTP/gRPC API | **无成熟 Rust 实现** |

**[I] 结论先行**：appkeeper 需要的「引擎」价值密度集中在最下面两层（存储 + API/生命周期），
而这恰好是 Rust 生态空缺最大的两层。Rust 生态提供的是「零件」，不是「整机」。

### 21.2 候选项目（含本轮补搜）

| 项目 | 状态（2026-11-29） | 实际定位 | 能否替代 Podman | 依据 |
|---|---|---|---|---|
| [youki](https://github.com/youki-dev/youki) | 活跃，7.7k star，v0.8.0（2026-11-23） | **OCI runtime**，README 自述「an implementation of the OCI runtime-spec in Rust, similar to runc」，被 docker/podman 以 `--runtime` 调用 | **否** | 无镜像拉取、无网络、无卷、无常驻 API；只吃 OCI bundle [F] |
| [conmon-rs](https://github.com/containers/conmon-rs) | 活跃，261 star | **pod 级 container runtime monitor**：CRI-O 每 pod 起一个 `conmonrs`，通过 OCI runtime 建容器、持有 stdio、转发日志、提供 attach/exec/port-forward、写退出码 | **否（是零件）** | 引擎通过 UDS 与它对话；它不做镜像/网络/卷/编排 [F] |
| [kuasar](https://github.com/kuasar-io/kuasar) | 1464 star，2026-06 有提交 | 多 sandbox 运行时，containerd 集成 | 否 | 是 containerd 生态的 runtime 插件，不是引擎 [F] |
| [rk8s](https://github.com/rk8s-dev/rk8s) | 579 star，WIP，README 明示「should not be used in production」 | 基于 youki 的**轻量 K8s**（RKL 运行时 + RKS 控制面 + Xline + Redfannel），支持 Compose 形态工作负载 | **否** | 形态是 K8s 集群，不是单机 Compose；WIP、无稳定库 API [F] |
| [Nucleus](https://github.com/sumant1122/Nucleus) | 51 star，v0.3.0，自述「minimalist…demonstration」 | 教学型引擎：namespaces/cgroups/overlayfs/bridge/NAT/卷/rootless，单二进制、无 daemon | 否 | 单一维护者、0.x、CLI-only、无事件流/API；0.2.0 曾发布到编译不过 [F] |
| [podbag](https://github.com/SteelCrab/podbag) | 13 star，beta | 无 daemon 单二进制引擎，**自有「按文件去重」镜像存储**（非标准 layer） | 否 | 生态/格式风险；体量与成熟度不足 [F] |
| [boxr](https://github.com/kchaitanya863/boxr) | 6 star，beta | rootless 引擎 + builder + compose | 否 | 0.1.x、beta [F] |
| [velarx](https://github.com/giuseppe/velarx) | 5 star，自述 experimental | 基于 composefs/fs-verity 的实验引擎 | 否 | 实验性 [F] |
| [kern](https://github.com/getkern/kern) | 497 star，活跃 | rootless 运行时 + sandbox（MCP 场景），带 compose 子命令 | 否 | 面向「跑不可信代码/AI agent」，非通用编排底座 [F] |
| [kiri](https://github.com/libracoder/kiri) | 14k star | 跨平台「container runtime」 | 否 | 定位与实现需独立审计，不作为基础设施依赖 [I] |
| [podlet](https://github.com/containers/podlet) | 1699 star，MPL-2.0 | **Quadlet 文件生成器**（Compose/Podman 命令 → systemd unit） | 否 | 把编排交给 systemd，与「appkeeper 独占重启」冲突 [F] |
| [Krustlet](https://github.com/krustlet/krustlet) | 最后一次提交 2023-10-02 | K8s kubelet 的 Wasm 实现 | 否 | 实际已停更 [F] |
| [kube-rs](https://github.com/kube-rs/kube) | v4.2.1，活跃 | K8s 客户端/Operator 框架 | 否 | 客户端，不是运行时 [F] |
| runwasi / wasmCloud / Spin | 活跃 | Wasm 运行时 | 否 | 模型不同（无 Linux namespace/镜像层） [F] |
| libkrun / krunvm | 活跃 | microVM | 否 | 模型不同（VM 而非容器） [F] |
| [netavark](https://github.com/containers/netavark) / [aardvark-dns](https://github.com/containers/aardvark-dns) | crates.io 2.1.0（2026-11-16） | Podman 的网络栈与容器名 DNS，**按 JSON 配置被调用的二进制**（「designed to work with Podman but also applicable for other OCI container management applications」） | 否（可复用零件） | 不是库 API；rootless 仍需 pasta/slirp4netns（C） [F] |

### 21.3 crates 生态（本轮核实）

| crate | 最新版本 / 时间 | 定位 | 结论 |
|---|---|---|---|
| [bollard](https://crates.io/crates/bollard) | 0.21.1 / 2026-08-16，7258 万下载 | Docker API 客户端（tokio/hyper），支持 unix socket、npipe、logs 解复用、wait、events；features 里有 `test_podman` | **成熟客户端**；若走 A 可直接用，代价是引入 tokio 运行时 [F] |
| [podman-rest-client](https://crates.io/crates/podman-rest-client) | 0.13.0 / **2024-08-25**（最后一次提交同日） | Podman REST 客户端，README 明示「primarily works with version 5 of the Podman API」 | 落后 Podman 6.2 两个大版本，**不采用** [F] |
| [podman-api](https://crates.io/crates/podman-api) | 0.11.0 / 2026-02-13 | 自述目标 libpod API **v4.5.1** | 落后，**不采用** [F]（第二轮已记） |
| [containerd-client](https://crates.io/crates/containerd-client) | 0.9.0 / 2026-04-15 | containerd gRPC 客户端（tonic/prost，构建需 protoc） | 只解决「连 containerd」，不解决引擎 [F] |
| [oci-client](https://crates.io/crates/oci-client) | 0.18.0 / 2026-09-18 | OCI distribution 客户端（oras 维护） | 自研引擎的拉取零件 [F] |
| [oci-spec](https://crates.io/crates/oci-spec) | 0.10.0 / 2026-05-27 | OCI runtime/image spec 类型 | 规格库 [F] |
| [libcontainer](https://crates.io/crates/libcontainer) | 0.8.0 / 2026-11-23 | youki 的容器创建库 | 0.x，非稳定嵌入 API [F] |
| [docker-api](https://crates.io/crates/docker-api) | 0.14.0 / **2023-06** | 老 Docker 客户端 | 停更 [F] |
| [shiplift](https://crates.io/crates/shiplift) | 0.7.0 / **2021-02** | 老 Docker 客户端 | 停更 [F] |
| [oci-distribution](https://crates.io/crates/oci-distribution) | 0.11.0 / **2024-03** | 已被 `oci-client` 取代 | 停更 [F] |

### 21.4 明确回答：没有可替代 Podman 的成熟 Rust 方案

**[R] 没有。** 具体地说：

- **没有**「Rust 版 containerd/Podman」：不存在一个提供镜像拉取 + 层存储 + 网络 + 卷 +
  生命周期 + 事件流 + 稳定 API 的成熟项目。[F/I]
- **唯一接近「全栈」的 rk8s** 是 WIP 的 K8s 实现，不是可嵌入库，也不是 Compose 语义。[F]
- **所有 0.x 引擎项目**（Nucleus/podbag/boxr/velarx/kern）都是 CLI-first、单一或少数维护者、
  无稳定 API、无长期兼容承诺；用它们等于把产品底座押在实验项目上。[I]
- **能复用的只有零件**：youki/libcontainer（执行）、oci-client（拉取）、netavark（网络）、
  bollard（客户端）。把它们拼成引擎的工作量落在「存储 + 卷 + 事件 + API + 安全默认值」，
  而这正是 Podman 已经做完的部分。[I]

## 22. 三条路线工程评估（任务 2）

### 22.1 评估基线：appkeeper 现有代码的集成面

| 模块 | 现状（代码坐标） | 容器后端要用到它的什么 | 改造量 |
|---|---|---|---|
| `src/transport.rs` | `Endpoint::parse` 接受任意路径（159 行起），`Endpoint::connect` 就是 `UnixStream::connect`（455 行起），`Conn` 支持 `set_read_timeout(None)` | Podman socket 是普通文件系统路径，可直接当 IPC 端点；Linux-only 首期**零平台改动** | 无 |
| `src/client.rs` | 手写 HTTP/1.1：`request()` 发 `Connection: close`，支持 chunked/EOF，`send()` 只接受 JSON body | 可照抄协议实现，但**不要复用控制面 Client**（它的错误语义、JSON 假设、70s 总超时都不适配 `wait`/`logs`） | 新增独立 `podman.rs` |
| `src/pump.rs` | `pump(reader: impl Read, ...)` 已泛化；EOF 时会把无换行尾行一并 flush（305–400 行）；但 `pump::start(out: ChildStdout, err: ChildStderr, ...)` 绑定具体类型（213 行） | 容器日志是 socket 的 stdcopy 复用帧，不是 `ChildStdout` | **必须**新增 `start_readers(impl Read, impl Read, ...)` + stdcopy 解复用 |
| `src/program.rs` | 7 态状态机 + 退避 + `startsecs/startretries/exit_codes`；`spawn()` 用 `Command::new(def.command)`，`tick()` 用 `child.try_wait()`（384 行起），`stop()` 用信号/进程组 | 状态机语义可复用；**但退出源、PID、stop 都必须抽象** | **中等**：抽 `ExitSource`/`Workload` |
| `src/supervisor.rs` | 主循环 ≤100ms tick 调 `p.tick(now)`；命令队列唯一写者 | 容器退出应由 `wait` 线程投递命令进队列，而不是 100ms 轮询 API | 中等 |
| `src/health.rs` | 单线程探 http/tcp/exec（exec 是**宿主机**命令） | http/tcp 可直接用（探发布端口）；exec 对容器应改为容器内 `/exec` | 小到中 |
| `src/server.rs` | `ProgramInfo`（47 行起）投影状态；`/v1`/`/api`/WS 同源 | 需要新增 image/container id/generation/oom 等字段 | 小 |
| `src/config.rs` | `ProgramRaw`/`AppRaw` 都是 `deny_unknown_fields`；`command` **必填**；`def_hash` 哈希整个 `ResolvedProgram` | `image` 字段必须显式建模；`command` 要变成二选一；新字段自动进入 hash → apply 能感知 spec 变化 | 中（机械但面广） |

**[I] 关键判断**：三条路线在「客户端」上的差异是 1–3 人周量级；在「与现有状态机/日志/状态投影
的集成」上的差异很小；真正的分水岭是**日志流能否分流**和**是否要自己实现存储/网络**。

### 22.2 A. Podman REST

**首期工程量（[I] 估算）**

| 工作包 | 内容 | 估算 |
|---|---|---|
| API 客户端 | unix socket + HTTP/1.1（可复用 `transport`）；`/_ping`、containers(create/start/wait/logs/inspect/list/delete/stop/kill/exec)、images(inspect/create)、volumes、networks、events；错误体 `{cause,message,response}`；stdcopy 解复用 | 1.5–2.5 人周 |
| 生命周期 | 一次性实例（§23）、代际命名、orphan 对账、失败启动/删除竞态、等待流重连 | 1–1.5 人周 |
| 与 appkeeper 集成 | `Workload`/退出事件、pump 泛化、config 模型、状态投影、WebUI 字段 | 2–3 人周 |
| 测试 | 契约测试（pin 版本）+ e2e + 失败注入 | 1–2 人周 |
| **合计** | | **约 6–9 人周（1.5–2 人月）** |

若改用 **bollard**：客户端工作量降到 ~0.5–1 人周（它已实现 logs 解复用、wait、events、
unix socket），代价是引入 tokio/hyper 运行时与一套模型转换。**[R] 建议首期手写最小客户端**：
appkeeper 的控制面本来就是 std + 手写 HTTP，为一个后端引入 async 运行时会让依赖面、构建时间
和二进制体积都上一个台阶；且我们需要显式处理的地方（`wait` 无读超时、日志流 EOF、错误体差异）
bollard 也帮不上多少。若后续要接第二个 provider，再评估 bollard。

**必须自行维护的组件**

1. **Podman 版本 pin + 契约测试**（JSON 字段、退出码、错误体、`wait`/`logs` 行为）。
2. **API service 生命周期**（见 §22.2.1）。
3. **stdcopy 解复用器**（8 字节头：stream type 1/2 + 3 字节 padding + 4 字节大端长度）。
4. **`wait` 陷阱防护**（§23.3）与**日志尾部完整性**（§23.4）。
5. **代际/对账**：容器名 + label + generation，启动时清理孤儿。
6. **错误映射**：Podman 的「容器在跑不能删」是 **500** 而不是 Docker 的 409；404/500 语义要按
   Podman 实测建模，不能照抄 Docker 文档。
7. **能力探测**：`/_ping` 的 `Api-Version`（本机 1.44）+ 启动时一次 `version`/`info`；
   不要依赖 URL 版本前缀（见 §23.3 的 `/v99` 实测）。

#### 22.2.1 service 生命周期的两种子形态

| | A1：systemd socket activation（用户倾向） | A2：appkeeper 自拉私有 service |
|---|---|---|
| 启动 | `systemctl --user start podman.socket`（或 system scope），只 start 不 enable | appkeeper spawn `podman system service --time 0 unix://<私有目录>/podman.sock` |
| 依赖 | systemd user 实例 +（系统服务场景）linger；root 服务要改用 system scope | 只需 podman 二进制 |
| 权限 | 继承 systemd 的 socket 权限（本机 unit `SocketMode=0660`） | appkeeper 自建 0700 目录，socket 实测 0600 |
| 空闲行为 | 5 秒无请求退出，socket 保留，下次连接自动拉起 | `--time 0` 常驻，appkeeper 退出时随之结束 |
| 实测 | 冷启动 38ms、空闲退出 5s、二次调用 43ms；**有 pending `wait`/`logs` 时不会退出**（§23.3） | 与本轮全部 [E] 的测试方式一致 |
| 风险 | root 服务调用 `systemctl --user` 会指向 root 的 user 实例而不是目标用户；无 systemd 的环境不可用 | 多一个受 appkeeper 管理的子进程；与系统 socket 同时运行需验证（§27） |

**[R] 建议：A1 为默认（有 systemd 时），A2 为回退（无 systemd、CI、测试）。** 两者共用同一个
HTTP 客户端；appkeeper 只把「确保 socket 可用」做成一个能力探测 + 一次启动尝试。

### 22.3 B. Podman CLI（为什么不选）

第二轮推荐 CLI 的核心论据是「无服务依赖 + daemonless」。本轮实测推翻了这个权衡：

1. **[E] CLI 无法分离 stdout/stderr。** Podman 6.2.1 的 `podman logs` **没有**
   `--stdout`/`--stderr` 旗标（实测报 `unknown flag`），输出是合流文本。appkeeper 现在是
   `out.log`/`err.log` 两个文件 + 两个 ring + WebUI 两条流；走 CLI 要么退化成一个流，
   要么自己猜（不可靠）。REST 的 stdcopy 帧天然分流（实测 type 1/2）。
2. **[E] CLI 拿不到 `LogPath`。** `podman inspect`（libpod 视图）没有 `LogPath` 字段；
   只有 Docker-compat 的 inspect 才有。CLI 路线因此**无法做崩溃后的按偏移续读**。
3. **[E] 每次调用都是新进程。** 本机实测：`podman version` 14ms、`podman ps -a` 30ms、
   `podman inspect`（不存在）38ms、`create+start` 183ms；REST 热态 `inspect` 7ms。
   N 个容器 ×（wait + logs + 状态查询）会持续产生进程与 libpod 数据库锁竞争。
4. **[E] CLI 的机器接口仍然是同一套 JSON。** 也就是说 CLI 路线的契约漂移风险**不比 REST 小**，
   而它换来的「无服务」在 A2 下同样可以拿到。
5. **CLI 唯一的真实优势**是「appkeeper 崩溃后不依赖任何常驻进程」；但 REST 路线下容器本来
   就由 conmon 持有，API service 也可按需拉起，这个优势并不成立。

**[I] 保留 CLI 的唯一场景**：目标环境禁止任何常驻 HTTP 服务且不允许 appkeeper 自拉
`podman system service`。这属于产品裁剪，不是工程默认。

### 22.4 C. Rust 自研执行层

**[I] 组件清单与工作量**

| 组件 | 可选零件 | 自研内容 | 估算 |
|---|---|---|---|
| 镜像拉取 | `oci-client`（oras） | registry 认证、重试、manifest/list 选择、并发下载 | 1–2 人月 |
| 镜像/层存储 | 无 | content store、tar/gzip/zstd 解包、whiteout、overlay/fuse-overlayfs 挂载、引用计数、GC | 2–4 人月 |
| 运行时 | youki `libcontainer`（0.x） | OCI spec 生成、rootfs 组装、stdio 管道、退出收割、`exec` | 1–2 人月 |
| 网络 | netavark + aardvark-dns（二进制） | netns 生命周期、JSON 配置生成、端口发布、rootless pasta/slirp4netns | 1–3 人月 |
| 卷 | 无 | 命名卷元数据/生命周期/权限映射 | 0.5–1 人月 |
| 日志 | 自己的 pump（**这是唯一比 Podman 更顺的地方**） | 容器 stdio → 现有 pump，天然分流、天然轮转 | 0.5 人月 |
| 健康/状态/API | 现有 | exec-in-container、状态库、崩溃恢复 | 1–2 人月 |
| 安全默认值 | 无 | seccomp/capabilities/AppArmor/SELinux/user namespace | 1–2 人月 |
| **合计** | | | **6–12 人月（MVP），之后持续维护** |

**rootless**：自研必须自己处理 `/etc/subuid`/`/etc/subgid`、`newuidmap`/`newgidmap`、
cgroup v2 委派、overlay 在 user namespace 的限制；这是 Podman 帮你做掉的部分。

**与现有代码的契合度**：**日志/退出/重启这三块最顺**（容器 stdio 直接进 pump，退出由
libcontainer 上报，restart 完全归 appkeeper），**其余全部最不顺**（存储/网络/卷/安全/发行版
矩阵都要自己扛）。

**[R] 否决理由**：这不是「实现一个后端」，而是「成为容器引擎厂商」。appkeeper 的定位是
轻量守护工具，自研执行层会让安全责任、内核兼容性和镜像生态全部落到本项目，长期成本
远高于 A，且与「首期仅 Linux、只跑现成镜像」的收敛目标背道而驰。

### 22.5 对比矩阵

| 维度 | A. Podman REST | B. Podman CLI | C. Rust 自研 |
|---|---|---|---|
| 首期工程量 | 6–9 人周 [I] | 6–9 人周，且终态更差 [I] | 6–12 人月 [I] |
| 必须自维护 | 客户端、stdcopy、wait 陷阱、service 生命周期、版本契约 | 客户端、JSON/退出码解析、合流日志、wait 子进程、版本契约 | 存储/网络/卷/安全/发行版矩阵 |
| 依赖 | 已装 Podman +（A1）systemd 或（A2）自拉 service | 已装 Podman | youki/oci-client/netavark/pasta… |
| stdout/stderr 分离 | **可以**（stdcopy type 1/2）[E] | **不可以**（6.2.1 无 `--stdout`）[E] | 可以（自己持有 pipe） |
| 退出码来源 | `wait` JSON / `inspect.State.ExitCode` [E] | `wait` stdout / `inspect` [E] | `libcontainer` 退出状态 |
| 日志续读（崩溃恢复） | `since` + `timestamps`，或 `LogPath` 偏移 [E] | 无 `LogPath`，只能按时间猜 [E] | 自己记录偏移，最可控 |
| 事件流 | `/events?stream=true`（Docker envelope + `timeNano`）[E] | `podman events` JSON Lines [F] | 自己实现 |
| 运行时重启策略冲突 | 默认 `no`，不设置即可 [E] | 同左 | 不存在 |
| 契约稳定性 | 官方 HTTP API（semver 声明），但版本前缀不被强制执行 [F/E] | 无正式稳定性承诺 [F] | 自己定义 |
| 与现有 transport | 直接复用 [E] | 不涉及 | 不涉及 |
| 与现有 pump | 需泛化 + 解复用 | 需接受合流 | 直接复用 |
| 测试成本 | 中（契约 + 失败注入） | 中高（解析漂移） | 极高 |
| 长期风险 | Podman 版本演进、systemd 依赖 | 同上 + 进程/解析脆弱 | 安全/内核/生态永续维护 |

### 22.6 结论

**[R] A。** 在「appkeeper 独占重启决策」这个前提下，A 是唯一能同时保住
**日志分流、退出码时间线、日志尾部完整性、崩溃后续读**四项能力的路线；B 在这四项里丢掉两项，
C 用 10 倍成本换回四项里的一项半（日志与重启），却把安全与生态风险全部内化。

## 23. 一次性实例：REST 下的接口序列与竞态（任务 3）

### 23.1 目标状态机

```text
(无) --create--> created --start--> running --exit--> exited --consume--> deleted
                    |                    |                 |
                    +--start 失败--------+                 +-- appkeeper 读退出码/日志后 DELETE
                                         +-- stop（TERM→KILL）
```

**[R] 一次性实例的关键约束**：**不调用 `start` 重启已退出的容器**（实测会重新执行并覆盖
`ExitCode`，日志追加），每次运行都用新名字（代际）新建。

### 23.2 实测调用序列（本机 Podman 6.2.1 rootless）

| 步骤 | 请求 | 实测响应 | 备注 |
|---|---|---|---|
| 0（可选） | `GET /v1.44/images/{name}/json` | 200 / 404 | pull policy 判断 |
| 0b（可选） | `POST /v1.44/images/create?fromImage=…&tag=…` | 200，流式 JSON lines（`{"status":…,"id":…}`） | 镜像不存在时 404 + `{"message":…}`；[I] 也可能出现 200 + error 行，需按流解析 |
| 1 | `POST /v1.44/containers/create?name=ak-<app>-<prog>-<gen>` | 201 `{"Id":…,"Warnings":[]}` | `HostConfig`: `NetworkMode`、`Binds`、`PortBindings`、`Init:true`、`AutoRemove:false`、`RestartPolicy:{Name:"no"}`、`LogConfig:{Type:"k8s-file",Config:{"max-size":"<大值>"}}` |
| 2 | `POST /v1.44/containers/{id}/start` | 204 | 网络/pasta 失败时 **500** + `{cause,message,response}`，容器停在 `created` |
| 3a | `POST /v1.44/containers/{id}/wait` | 挂起直到退出，返回 `{"StatusCode":42,"Error":null}` | 必须**无读超时**；连上后再等 |
| 3b | `GET /v1.44/containers/{id}/logs?stdout=1&stderr=1&follow=1` | chunked，stdcopy 帧；容器退出后 EOF | 从**头**开始读并跟随（实测迟挂也能拿到早期输出） |
| 4 | `GET /v1.44/containers/{id}/json` | `State.{Status,ExitCode,OOMKilled,StartedAt,FinishedAt}`、`LogPath` | `LogPath` **只有 compat inspect 有** |
| 5 | `DELETE /v1.44/containers/{id}?force=1` | 200 | 不存在时 404（幂等处理） |

**[E] 两个容易踩的 API 形状差异**：

- **libpod create 的 name 必须放在 body 里**；放在 `?name=` 会被静默忽略并创建随机名容器
  （本轮实测：`POST /v4.0.0/libpod/containers/create?name=akp2` 返回 201，随后
  `containers/akp2/start` 404）。Docker-compat 才是 `?name=`。
- **libpod wait 返回裸文本**（`42`），**compat wait 返回 JSON**（`{"StatusCode":42}`）；
  两者错误体都是 libpod 的 `{cause,message,response}`，不是 Docker 的 `{message}`。

### 23.3 `wait` 的四个陷阱（全部实测）

| 场景 | 结果 | 工程含义 |
|---|---|---|
| 容器 **created（从未 start）** + libpod `wait?condition=exited` | **200，body `0`** | 假成功：绝不能拿到「0 退出」就当真 |
| 容器 created + compat `wait`（默认 not-running） | **200，`{"StatusCode":-1}`** | 同上，`-1` 必须被识别为「未启动」 |
| 容器 created + libpod `wait?condition=running` | 阻塞（符合预期） | 可用作「等真正跑起来」，但已退出的容器会怎样需逐版本验证 |
| 容器 created + compat `wait?condition=running` | **400 `not a valid docker condition`** | compat 只接受 `not-running/next-exit/removed` |
| 容器已 exited + `wait` | 立即返回真实退出码 | 崩溃恢复可用 |
| 容器已删除 + `wait` | **404** | 必须区分「外部删除」与「崩溃」 |
| `AutoRemove`（`--rm`）+ 退出后 2s 再 `wait` | **404**（0.3s 时还能拿到 7） | **禁用 AutoRemove**（第二轮结论在本轮复现） |
| 等待中 `DELETE ?force=1`（容器在跑） | delete 200，**wait 返回 137** | 强删会被误认成「容器被 SIGKILL」；需要代际/原因标记 |
| 等待中 `systemctl --user stop podman.service` | wait 收到 **HTTP 200 + 截断响应**（curl rc 18），容器仍在运行 | 连接中断 ≠ 容器退出；必须重新 inspect 并重挂 wait |

**[E] `wait` 与 service 空闲退出**：Podman 的 API service 默认 5 秒空闲退出，但**有 pending
`wait`/`logs?follow=1` 时不会退出**（实测 12 秒的容器，service 全程 active，wait 正常拿到 33；
最后一条流关闭后 5–6 秒才 inactive）。所以「按需 socket activation」与「长等待」可以共存。

**[E] 版本前缀不被强制执行**：`/v99.0.0/libpod/containers/json`、`/v1.57/containers/json`
都返回 200。不能靠 URL 版本号保证行为；必须在 `/_ping` 读取 `Api-Version`（本机 1.44）
并做能力探测。

### 23.4 `logs`：解复用、尾部与轮转

**[E] 帧格式**：两个端点（`/v1.44/containers/{id}/logs` 与 `/v4.0.0/libpod/.../logs`）都返回
Docker stdcopy 复用流：`[1 字节 stream][3 字节 0][4 字节大端长度][payload]`，`1=stdout`、
`2=stderr`。实测输出顺序与进程写序一致（`out1`、`err1`、尾行）。

**[E] 尾部不会丢（在正确配置下）**：

- 2000 行 + **末行无换行** 的容器，`follow=1` 与退出后 batch 读取 **逐字节相同，5/5 次**；
  末行 `FINAL-PARTIAL` 完整出现在独立帧里。
- **迟挂 follow**（容器已输出第一行、1 秒后才连上）仍能拿到早期输出，然后继续跟随：
  `logs?follow=1` 的语义是「从头读 + 跟随」。
- 已退出容器再 `follow=1`：返回全量并立刻 EOF（不挂住）。
- journald 默认驱动下 3/3 次 follow 与 batch 也一致；但 journald 是外部依赖，**不建议**。
- **`DELETE` 之后日志随容器消失**：`/logs` 与 `wait` 均 404。**必须先消费、后删除。**

**[E] 轮转会丢日志（关键）**：`LogConfig.Config.max-size=4kb` + 800 行输出后，
`ctr.log` 只剩 **4 行 / 300 字节**，容器目录里**没有备份文件**，`/logs` 也只返回 4 帧。
Podman 文档说「只设 max-size 时 conmon 默认保留 1 个备份」，但本机 conmon 2.2.1 实测未见备份，
且**`/logs` 不会读取轮转前的数据**。结论：**appkeeper 不得设置小的 `max-size`**。

**[E] `LogPath` 的位置**：只有 Docker-compat inspect（`GET /v1.44/containers/{id}/json`）
有 `LogPath`；libpod inspect 的顶层字段里**没有** `LogPath`。k8s-file 的文件格式为
`<RFC3339Nano> <stdout|stderr> <F|P> <content>`，`P` 表示该行尚未结束（无换行），
因此文件本身可以无损恢复尾行。

**[E] 查询参数**：`tail=N`、`since=<unix 秒>`、`timestamps=1` 均可用；`timestamps=1` 的
前缀是纳秒精度 RFC3339。`since` 是**秒级且包含边界**，因此续读会产生最多 1 秒的重复行，
需要按纳秒时间戳去重。

### 23.5 崩溃恢复与续读

**[F] 容器在 appkeeper 退出后继续运行**（daemonless，conmon 持有），可用 label + 名字重新认领。
第二轮已实测；本轮用 REST 复现了 inspect/list 的可达性。

**[R] 续读策略（按可移植性排序）**：

1. **API 级（推荐）**：appkeeper 记录每个流最后消费的**纳秒时间戳**；重启后
   `GET /logs?...&timestamps=1&since=<秒>`，丢弃 `ts <= last_ts` 的行，再继续 follow。
   优点：不依赖 Podman 内部路径与文件格式；缺点：依赖纳秒时间戳的单调性与唯一性。
2. **文件级（可选优化）**：从 compat inspect 取 `LogPath`，记录 `ctr.log` 的**字节偏移**，
   重启后 `seek` 续读并自行解析 k8s-file 行。优点：精确、无重复；缺点：耦合存储布局。
3. **不续读**：重启后从「现在」开始，接受一段空洞。**不可接受**（日志是产品承诺）。

**[E] 顺序纪律**：退出码必须先落盘/入内存，再 `DELETE`。若在两者之间崩溃，容器还在，
`inspect.State.ExitCode` 仍可读；一旦先删，退出码与日志永久丢失。

### 23.6 建议的落地序列（伪代码）

```text
start(program):
  ensure_runtime()                      # A1: systemctl --user start podman.socket（idempotent）
                                        # A2: spawn podman system service --time 0（幂等探测）
  ensure_image(pull_policy)             # inspect → 404 时 create（流式消费到 EOF）
  gen = next_generation()
  id = POST /containers/create?name=ak-<app>-<prog>-<gen>
       AutoRemove=false, RestartPolicy=no, Init=true, LogConfig=k8s-file(max-size=<大值>)
  POST /containers/{id}/start           # 非 2xx → 启动失败：delete + 退避（不进入 exited）
  inspect → 确认 Running（防 created-wait 陷阱）
  spawn wait_thread(id)  -> Command::ContainerExited{gen, code, oom}
  spawn log_thread(id)   -> stdcopy_demux -> pump(out, err) -> EOF

on exit_event(gen, code):
  join log_thread（或 fallback batch /logs，取全量）
  inspect → 记录 ExitCode/OOMKilled/FinishedAt
  DELETE ?force=1
  把 code 交给现有状态机（restart/backoff/exit_codes 语义完全不变）

stop(program):
  POST /containers/{id}/stop?t=<stop_timeout>    # TERM → t 秒 → KILL
  wait 返回（143 或 137）
  join log_thread
  DELETE ?force=1

daemon_restart:
  按 label 列出容器 → running: adopt + 续读；exited: 读退出码 + 续读 + 删除
  created: 删除（上次启动中途崩溃）
```

### 23.7 明确回答「日志尾部会不会丢」

**不会丢，但前提是四条纪律同时成立**：

1. **日志驱动用 `k8s-file`**（不要 journald：它是外部依赖，保留/轮转不受 appkeeper 控制）。
2. **不设小的 `max-size`**：本机实测 4kb 轮转后 `/logs` 只剩最后 4 行且无备份。建议设为
   足够大的安全上限（例如 100MB）或干脆不设；appkeeper 自己的日志文件照常轮转。
3. **先消费、后删除**：`DELETE` 之后 `/logs` 是 404。
4. **以 follow 流 EOF 作为「日志完整」的信号**；若 wait 先返回，先 join 日志线程；
   日志线程异常则回退到 batch `/logs`（容器未删，batch 一定完整）。

会丢的情况（都可通过上面的纪律排除）：`AutoRemove`/`--rm` 竞态、`DELETE` 后读、
小 `max-size` 轮转、外部删除容器、journald 轮转、service 被停后未重连。

## 24. 与现有 appkeeper 模块的契合度（具体到代码）

| 模块 | 需要的改动 | 风险/说明 |
|---|---|---|
| `src/config.rs` | `ProgramRaw` 新增 `image`/`pull`/`ports`/`volumes`/`network`/`init` 等；`command` 变二选一；`ResolvedProgram` 增加 `kind`（Native/Container）或 `command: Option` + `image`；校验 `image` xor `command`；容器程序在首期**拒绝** `user/group/umask` | `deny_unknown_fields` 意味着字段必须显式建模；`def_hash` 哈希整个 `ResolvedProgram`，新字段会自动进入 apply 的 pending 判定（好事：spec 变化 → 重建容器） |
| `src/registry.rs` | compose 预览/脚手架/占位 pending 展示要认识容器字段 | 与原生程序共用同一注册表，勿新开一套 |
| `src/program.rs` | 抽出 `ExitSource`（`Child::try_wait` vs 容器 wait 事件）与 `Workload::stop`；状态机本体（Starting/Running/Backoff/Exited/Stopped/Fatal/Stopping）保持唯一 | 不要把容器塞进 `ManagedProgram.child`；否则 stop 会向 Podman 客户端 PID 发信号（无效） |
| `src/pump.rs` | 新增 `start_readers(out: impl Read + Send, err: impl Read + Send, …)`；新增 stdcopy 解复用线程/函数；`pump()` 的 EOF 尾行 flush 已经正确 | 这是**唯一必须碰的日志代码**；解复用器要单测（短帧、跨帧、空帧、未知 stream type） |
| `src/health.rs` | http/tcp 不变；exec 若要支持容器，改为 `POST /containers/{id}/exec` + `POST /exec/{id}/start` + `GET /exec/{id}/json`（实测可用） | 首期也可只支持 http/tcp，把 exec 标为「暂不支持」 |
| `src/server.rs` | `ProgramInfo` 增加 `image`、`container_id`（短）、`container_pid`、`generation`、`oom_killed` | 必须 `/v1`、`/api`、WS 三处同源 |
| `src/supervisor.rs` | wait/log 线程把事件投递进命令队列（保持单写者）；启动时 orphan 对账；`Remove` 前先 stop+delete 容器 | 100ms tick 不应轮询 Podman API |
| `src/transport.rs` | 复用 `Endpoint`（路径形态）+ `Conn`；`wait`/`follow` 用 `set_read_timeout(None)` | Linux-only 首期无需新平台代码；socket 路径受 `sun_path` 限制 |
| `src/client.rs` | **不要**扩展控制面 Client；新增 `podman.rs`（自己的错误映射、流式读取、无超时 wait） | 控制面客户端的 70s 总超时与 JSON-only 假设不适合容器 API |

## 25. 最终推荐与首期范围（任务 4）

### 25.1 推荐

**[R] 路线 A（Podman REST，Docker-compat 面）+ 一次性容器实例 + `Init=true` + `restart=no`。**

- **API 面**：以 Docker-compat 为主（`/v1.40`…`/v1.44`，启动时用 `/_ping` 的
  `Api-Version` 协商），因为它在 `LogPath`、`wait` JSON、`HostConfig.LogConfig/Init/PortBindings`
  上最完整；libpod 只在 compat 缺能力时使用（本轮未发现必需项）。
- **服务**：A1（systemd socket activation）默认，A2（自拉私有 service）回退。
- **容器**：一次性、代际命名、label 归属、`AutoRemove=false`、`Init=true`、
  `RestartPolicy=no`、`LogConfig=k8s-file`（大上限或无上限）。
- **健康**：appkeeper 自己的 http/tcp 探测；exec 首期可选（容器内 `/exec`）。
  同时建议 `--no-healthcheck` 或至少不依赖镜像 HEALTHCHECK，避免双份探测与 `health-on-failure`。

### 25.2 首期必须砍掉的范围（否则做不完）

1. **命名卷**：只支持 bind mount（`/host:/container[:ro]`）。命名卷涉及创建/清理/数据归属
   语义，需要单独 spec；`remove app` 默认不删任何数据。
2. **自定义网络/IPAM/DNS 别名/静态 IP/overlay/macvlan**：每程序只允许
   `network = "none" | "host" | "bridge"`（后者用 Podman 默认 bridge + `ports`）。
3. **registry 认证 UI / 私有 registry 管理**：复用用户已有的 `podman login`（auth.json）；
   首期只承诺公开 registry + 预登录场景。
4. **`entrypoint` 覆盖**：`args` 只作为 CMD 覆盖；ENTRYPOINT 覆盖延后。
5. **容器内 `user/group/umask`**：首期显式报错（「容器程序不支持 user/group/umask」），
   避免静默无效；`--user/--userns` 映射放到二期。
6. **build / compose.yml / profiles / secrets / configs / deploy / 多机**。
7. **Windows/macOS**：连「Podman machine」都不承诺。
8. **appkeeper 重启后的「原地继续运行」**：见 §26 的拍板项；首期若选 adopt，必须实现续读。
9. **资源限制（CPU/内存）**：需要 cgroup v2 委派，二期。
10. **容器事件持久化/历史**：退出历史沿用 appkeeper 自己的 `total_exits`/`last_exit`。

### 25.3 分阶段建议

| 阶段 | 内容 |
|---|---|
| Phase 1 | 上述范围内的一次性容器；bind mount；none/host/bridge+ports；k8s-file 日志进 pump；wait/log 线程；orphan 对账；`ak ps`/WebUI 字段；e2e（none/host） |
| Phase 2 | 命名卷；exec 健康；`--user/--userns`；资源限制；pull 策略细化（digest/重试） |
| Phase 3 | 自定义网络/别名；registry 认证管理；bench 容器场景；多 provider 抽象（若确有第二运行时） |

## 26. 仍需用户拍板的产品问题（不替用户决定）

1. **appkeeper 重启后的容器处置**：adopt（不停机，但必须实现日志续读）vs recreate（简单，
   但每次重启都中断服务）。这直接决定 Phase 1 是否必须做续读。
2. **命名卷是否进首期**：DB/有状态服务的持久化模型是 bind mount 还是命名卷？卷的删除/备份
   语义由谁负责？
3. **容器 `args` 语义**：覆盖镜像 CMD，还是追加？是否需要 `entrypoint` 覆盖？
4. **服务生命周期**：接受 A1（依赖 systemd user 实例 / linger）还是 A2（appkeeper 自拉
   `podman system service`，等于一个受管子进程）？两者都接受时默认哪个？
5. **身份模型**：appkeeper 以登录用户跑（rootless Podman）还是 root 系统服务（rootful
   Podman）？是否需要多用户/多实例？「系统 appkeeper 看不到用户 rootless 容器」是否接受？
6. **exec 健康检查**：必须在容器内执行（需要 `/exec`），还是首期只支持 http/tcp？
7. **默认网络策略**：默认 `none`（最安全但多数服务不可用）、`host`、还是每个 app 一个
   bridge？端口发布是否是首期硬需求（rootless 需要 pasta + `/dev/net/tun`）？
8. **日志保留上限**：不设上限（磁盘风险）还是设大上限（长时间停机时可能丢最旧日志）？
   可接受的最长「appkeeper 不在线」窗口是多少？
9. **一次性实例的 writable layer 丢弃**是否被接受：有状态服务必须显式挂卷，否则每次崩溃
   都丢容器内写的数据。是否需要在 `validate` 阶段对「restart != no 且无卷」给出警告？
10. **`init=true` 是否作为默认**：本轮实测 PID 1 默认忽略 SIGTERM，没有 init 时
    `stop_timeout` 必然走到 SIGKILL（退出码 137）。默认 true 会改变退出码分布
    （143 vs 137），影响 `restart=on-failure` 的判断。
11. **最低 Podman 版本承诺**：只承诺 6.x，还是 5.x+6.x？（本轮只在 6.2.1 上验证）
12. **`remove` 语义**：删除 app 时是否删除容器/网络？镜像和 bind mount 数据默认保留？

## 27. 实施前必须复核（第三轮）

- [ ] 目标发行版的 Podman 5.x/6.x：`wait`（created → 0 / -1）、`logs` 帧、`LogPath`、
      `log_configuration` 字段、`stop` 参数名（compat `t` / libpod `timeout`）逐版本复测。
- [ ] k8s-file 轮转备份：文档称「只设 max-size 时保留 1 个备份」，本机 6.2.1 实测无备份且
      `/logs` 不读旧文件；换 conmon 版本复核，再决定 `max-size` 策略。
- [ ] `since`/`timestamps` 在目标版本的精度、边界包含性与去重可行性。
- [ ] `LogPath` 在目标版本是否稳定、是否对 libpod 创建的容器也可从 compat inspect 读取。
- [ ] 同一存储上同时运行「systemd socket 的 service」与「appkeeper 自拉 service」是否安全
      （libpod 数据库锁）；首期应二选一，不并存。
- [ ] `systemctl --user` 在目标部署形态下可用（linger / 系统服务 / 无 systemd 发行版）。
- [ ] rootless 网络：`/dev/net/tun` + pasta 是否可用；本机不可用，CI 需要能跑 bridge 的宿主
      或只用 none/host。
- [ ] rootful 与 rootless 的 `Api-Version`、默认 log driver（本机 journald）、镜像存储路径差异。
- [ ] `Init=true` 在目标 Podman 的默认值（`containers.conf [containers] init`）与 `/run/podman-init`
      的存在性。
- [ ] 镜像 HEALTHCHECK 是否会被执行、是否需要用 `--no-healthcheck` 关闭。
- [ ] 外部删除/强删容器时 `wait` 的返回（本机实测强删 → 137），以及 appkeeper 如何归因。
- [ ] API service 重启导致 wait 截断（本机 HTTP 200 + 半包）后的重连与去重。
- [ ] `appkeeper-bench` 扩展容器场景：启动延迟、重启退避、日志吞吐、N 容器并发。

## 28. 来源索引（第三轮）

**Podman（官方）**

- https://docs.podman.io/en/latest/markdown/podman-system-service.1.html
  （Docker v1.40 兼容层 + Libpod 层；「Both APIs are versioned, but the server does not reject
  requests with an unsupported version set」；socket activation；安全模型：API 等价该用户任意代码执行）
- https://docs.podman.io/en/latest/_static/api.html 、
  https://docs.podman.io/en/latest/_static/swagger.yaml
  （`LogConfigLibpod.{driver,options,path,size}` 等 schema）
- https://docs.podman.io/en/latest/markdown/podman-run.1.html
  （默认 log driver journald；`--init` 默认 false；`--health-on-failure` 默认 none；
  `max-file`/轮转说明；restart policy 语义）
- https://docs.podman.io/en/latest/markdown/podman-wait.1.html
- https://docs.podman.io/en/latest/markdown/podman-logs.1.html
- https://docs.podman.io/en/latest/markdown/podman.1.html（daemonless、退出码 125/126/127）
- https://github.com/containers/podman/blob/main/libpod/doc.go
  （libpod 库不稳定；稳定接口是 HTTP API + Go bindings —— 第二轮已核）

**systemd / 本机 unit（[E]）**

- `/usr/lib/systemd/user/podman.socket`、`/usr/lib/systemd/user/podman.service`
  （`SocketMode=0660`、`DirectoryMode=0700`、`Type=exec`、`ExecStart=/usr/bin/podman … system service`，
  无 `--time` → 默认 5 秒空闲退出）
- `/usr/lib/systemd/system/podman.socket`（rootful 同构）

**Rust 生态（本轮核实）**

- https://github.com/youki-dev/youki（OCI runtime；README 自述 similar to runc）
- https://github.com/containers/conmon-rs（pod 级 monitor）
- https://github.com/kuasar-io/kuasar
- https://github.com/rk8s-dev/rk8s（WIP，不用于生产）
- https://github.com/getkern/kern
- https://github.com/sumant1122/Nucleus
- https://github.com/SteelCrab/podbag
- https://github.com/kchaitanya863/boxr
- https://github.com/giuseppe/velarx
- https://github.com/containers/podlet
- https://github.com/krustlet/krustlet（最后提交 2023-10-02）
- https://github.com/kube-rs/kube
- https://github.com/containers/netavark 、 https://github.com/containers/aardvark-dns
- https://crates.io/crates/bollard 、 https://crates.io/crates/podman-rest-client 、
  https://crates.io/crates/podman-api 、 https://crates.io/crates/containerd-client 、
  https://crates.io/crates/oci-client 、 https://crates.io/crates/oci-spec 、
  https://crates.io/crates/libcontainer

**本仓库代码坐标（用于 §24）**

- `/data/workbench/repos-ai/appkeeper/src/transport.rs`（`Endpoint::parse` 159、`connect` 214/455）
- `/data/workbench/repos-ai/appkeeper/src/client.rs`（`request` 204、`Connection: close`）
- `/data/workbench/repos-ai/appkeeper/src/pump.rs`（`start` 213、`pump` 305、EOF 尾行 384 起）
- `/data/workbench/repos-ai/appkeeper/src/program.rs`（7 态 17、`tick` 384、`stop` 541）
- `/data/workbench/repos-ai/appkeeper/src/health.rs`（http/tcp/exec 探测）
- `/data/workbench/repos-ai/appkeeper/src/server.rs`（`ProgramInfo` 47）
- `/data/workbench/repos-ai/appkeeper/src/supervisor.rs`（100ms tick 3835、命令枚举 365）
- `/data/workbench/repos-ai/appkeeper/src/config.rs`（`ProgramRaw` 1328、`ResolvedProgram` 1798、
  `def_hash` 1910、`command` 必填 1936）
