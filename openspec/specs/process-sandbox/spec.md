# process-sandbox Specification

## Purpose
限制 Linux 原生程序的 CPU、内存和文件访问范围，让可信程序异常或误操作时减少对宿主机的影响，同时保留 appkeeper 的直接子进程守护模型。

## Requirements

### Requirement: 可选的资源与文件隔离

每个原生程序 SHALL 支持可选 `sandbox` 配置；不声明该表或声明 `sandbox = {}` 时，CPU、内存、文件与网络行为与未配置沙箱完全一致。`cpu`、`mem`、`file` 任一字段省略时 MUST NOT 施加对应限制，MUST NOT 用其他限制的内置默认值替代省略语义。

沙箱只用于降低可信程序的意外影响面，MUST NOT 被描述为抵御主动寻找逃逸方法的恶意代码的完整安全边界。首期 MUST NOT 声明支持网络隔离；配置沙箱不改变程序的既有网络访问能力。

#### Scenario: 空配置保持现有行为

- **WHEN** 程序不声明 `sandbox`，或声明 `sandbox = {}`
- **THEN** 程序按未配置沙箱的方式运行，不要求 cgroup 或 Landlock 可用

#### Scenario: 只声明 CPU 限额

- **WHEN** 程序声明 `sandbox = { cpu = 2 }`
- **THEN** 程序及其派生进程合计最多使用两个 CPU 核，其内存与文件访问不因该配置受到额外限制

#### Scenario: 省略 file 不启用文件隔离

- **WHEN** 程序只声明 `sandbox = { mem = "100MB" }`
- **THEN** 该程序的内存受到限制，文件访问范围保持未配置沙箱时的行为

### Requirement: 文件访问白名单

声明 `file` 时，程序及其继承该限制的派生进程 SHALL 仅能访问白名单中的目录及其子路径。每条规则为 `"<绝对目录>:<权限>"`，权限仅支持 `r` 与 `rw`；`r` 允许读取、列目录与执行文件，`rw` 在 `r` 的基础上允许创建、修改、删除、重命名及截断文件内容。子目录的更宽权限 SHALL 覆盖祖先目录的较窄权限，结果与规则书写顺序无关。

`file = []` SHALL 拒绝全部文件访问，与省略 `file` 的含义不同。`work_dir`、`/tmp` 与系统动态库目录 MUST NOT 被隐式加入白名单；需要它们的程序 SHALL 显式声明。白名单 MUST NOT 扩大 Unix 用户、文件权限或其他系统访问控制原本不允许的能力。

该能力只限制 Landlock 能覆盖的文件访问；`chmod`、`chown` 等元数据操作不在本首期保证范围内。已经由 appkeeper 建立并交给子进程的 stdout/stderr 管道 SHALL 保持可用。

#### Scenario: 项目只读、数据目录可写

- **WHEN** 程序配置 `file = ["/data/project/demo:r", "/data/project/demo/data:rw"]` 后运行
- **THEN** 程序可以读取和执行项目目录中的文件、修改 data 目录中的文件，但不能修改项目目录中的其他文件或访问白名单外的路径

#### Scenario: 子目录权限覆盖父目录

- **WHEN** 同一父目录声明为 `r`，其子目录声明为 `rw`，并交换两条规则的顺序分别运行
- **THEN** 两种顺序下子目录均可读写，父目录其他内容保持只读

#### Scenario: 空文件白名单

- **WHEN** 程序显式声明 `file = []` 并尝试读取、创建或执行任意路径下的文件
- **THEN** 对应文件访问被内核拒绝，而不是被视为不限制文件访问

#### Scenario: 沙箱程序日志仍被接管

- **WHEN** 启用文件白名单的程序向 stdout 或 stderr 输出日志
- **THEN** appkeeper 仍按既有日志配置落盘、保留环形缓冲并提供日志查询

### Requirement: 进程树资源限额

`cpu` SHALL 为正数，单位为一个 CPU 核，支持小数；`mem` SHALL 为正的字节数或使用现有大小字符串语法，其中 `MB`、`GB` 按 1024 进制解析。两项限制 SHALL 覆盖受管程序及其派生进程的合计用量，而不是分别给每个进程同样限额。

内存达到限额时 SHALL 由内核按 cgroup 规则处理，包括回收压力和必要的 OOM 终止；appkeeper 收到子进程退出后 SHALL 按既有重启、退避和 `exit_codes` 语义处理，不额外承诺保证服务存活。

资源限额 SHALL 经一个不含成员进程的分支 cgroup 施加。appkeeper SHALL 从 daemon 自身 cgroup 的父级起逐级向上，选择第一个同时满足以下条件的祖先：没有成员进程；`cgroup.subtree_control` 已启用 `cpu` 与 `memory`；允许 appkeeper 在其下创建子组。appkeeper SHALL 在该祖先下创建或复用名为 `ak-sandbox` 的分支，在分支内启用这两个控制器，并把每次运行的叶子 cgroup 放在分支下。appkeeper MUST NOT 写任何祖先 cgroup 的 `cgroup.subtree_control`。

#### Scenario: 分支落在最近的合格祖先

- **WHEN** daemon 运行在 `<A>/ak.scope`，`A` 没有成员进程且已向子组启用 `cpu` 与 `memory`
- **THEN** 叶子 cgroup 位于 `<A>/ak-sandbox/` 下，程序读到的 `cpu.max` 与 `memory.max` 和声明一致

#### Scenario: 跳过不合格的中间层

- **WHEN** daemon 的直接父级仍有成员进程或未启用 `cpu`，而更上一级的祖先满足全部条件
- **THEN** 分支落在那个满足条件的祖先下，而不是直接父级下

#### Scenario: 未使用资源限额时不建分支

- **WHEN** 声明了沙箱的程序都没有 `cpu` 或 `mem`
- **THEN** appkeeper 不创建分支 cgroup，也不写任何 cgroup 控制器文件

#### Scenario: 进程树共享内存上限

- **WHEN** 程序声明 `mem = "100MB"` 并派生多个子进程，进程树合计常驻内存持续超过 100 MiB
- **THEN** 限额作用于整个进程树，内核按内存上限进行处理，appkeeper 的退出状态与重启决策保持既有语义

#### Scenario: 非法资源限额被拒绝

- **WHEN** 程序的 `cpu` 为零、负数、非有限数，或 `mem` 为零、负数、非法大小
- **THEN** 配置校验失败并指出对应字段，不启动程序

### Requirement: 限制应用失败不静默降级

对非空沙箱，appkeeper SHALL 在业务程序开始执行前完整建立所有已声明的限制。Landlock 不可用或无法建立、应用所需规则，cgroup v2 不可用、控制器未委派、目录不可写、限制写入失败或进程加入失败时，SHALL 拒绝启动该程序并报告失败的能力与原因；MUST NOT 以未隔离或仅部分隔离的状态继续执行业务程序。

运行身份是 root 还是普通用户 MUST NOT 被用作能力判断的替代。appkeeper SHALL 依据实际内核接口、当前 cgroup 层级和控制器状态判断可行性，MUST NOT 自动 sudo、修改 systemd 配置或改变宿主机全局控制器设置。

#### Scenario: Landlock 不可用

- **WHEN** 程序声明 `file`，但当前内核未启用 Landlock 或不支持所需规则
- **THEN** 该程序不启动，错误说明文件隔离不可用及失败原因，其他未请求沙箱的程序不受影响

#### Scenario: cgroup 未委派

- **WHEN** 程序声明 `cpu` 或 `mem`，而从 daemon 的 cgroup 向上没有任何无成员进程、已启用这两个控制器且可写的祖先
- **THEN** 该程序不启动，错误从近到远逐级给出被否决的 cgroup 路径与原因（有成员进程、缺 `cpu`/`memory` 或不可写），不以无资源限额的状态运行

#### Scenario: 只写自建的 cgroup

- **WHEN** 分支已建立在祖先 `A` 下，带资源限额的程序正在运行
- **THEN** `A` 及更上层的 `cgroup.subtree_control` 保持原值，appkeeper 只在分支与叶子内写入

#### Scenario: 组合限制部分失败

- **WHEN** 程序同时声明 CPU、内存与文件限制，而其中任一限制无法完整应用
- **THEN** 业务程序不执行，appkeeper 清理本次启动产生的临时资源并给出失败原因

### Requirement: 平台与生命周期边界

`sandbox` SHALL 仅在 Linux 上可用；非 Linux 平台出现该表时 SHALL 在配置加载与校验阶段明确拒绝。仅 Linux 的 Unix 平台 MUST NOT 因 `user`、`group`、`umask` 的支持而被误认为支持沙箱。

沙箱 SHALL 参与程序定义差异检测：配置变更经现有 reload/apply 流程生效，重启后使用新限制。程序退出、被停止或配置删除时，appkeeper SHALL 清理其拥有的临时 cgroup 等运行时资源；未声明沙箱的程序行为与资源生命周期保持原状。daemon 退出且分支已空时 SHALL 一并清理分支，分支非空时 MUST NOT 删除。

#### Scenario: Windows 配置被拒绝

- **WHEN** 在 Windows 上加载包含 `sandbox = { cpu = 1 }` 的程序
- **THEN** 校验失败并明确说明沙箱仅支持 Linux，不启动程序

#### Scenario: 配置变更通过 apply 生效

- **WHEN** 已运行程序的 `mem` 或 `file` 声明被修改，用户执行 `ak apply`
- **THEN** 程序按既有 apply/重启流程使用新沙箱配置运行，旧配置拥有的临时资源被清理

#### Scenario: 退出后清理运行时资源

- **WHEN** 配置 CPU 或内存限制的受管程序退出或被停止
- **THEN** appkeeper 在本次进程树完全退出后清理该次运行拥有的叶子 cgroup，不影响其他程序

#### Scenario: 分支随 daemon 清理

- **WHEN** daemon 停止全部程序后退出，`ak-sandbox` 分支已没有子组
- **THEN** 分支被删除；分支内仍有其他运行留下的叶子时保留分支
