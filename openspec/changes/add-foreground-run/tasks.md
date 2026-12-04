## 1. 前置与声明装载

- [x] 1.1 前置条件：`unify-name-desc` 已合入 main（`[app] name` / `desc` 两段可用，`id` 与 `description` 被拒）；验证：该变更已归档或其任务全部完成，`cargo test -p appkeeper` 在 main 上为绿
- [x] 1.2 在 `src/main.rs` 增加顶层 `Dev` 子命令：位置参数 `dir`（缺省 `.`）、`-f/--file`、可重复 `-e/--env`；其余旗标由 clap 以未知参数拒绝（退出 2）；全局 `-c` 仍可用；验证：`ak dev --restart always`、`ak dev --name web`、`ak dev --desc web` 均退出 2
- [x] 1.3 root 拒绝：把「euid 为 0 / 提权令牌 → 拒绝」抽成接收 euid 的纯函数，在读取声明之前调用，以 2 退出并提示去掉 sudo；Windows 检查提权令牌；验证：纯函数单测覆盖 0 与非 0；e2e 在可无密码提权时以 root 跑一次断言退出 2 且无文件产生，不可提权时标记跳过
- [x] 1.4 抽出「只装载 app 声明」的配置入口（`src/config.rs`）：复用 `[program.*]` / `[app]` 解析与字段校验，但不校验 daemon 必需键；显式 `-c` 时只合并 `[app-default]`；验证：无 `/etc/appkeeper/daemon.toml` 时单测可装载，`log_dir` 相对路径不导致拒绝
- [x] 1.5 复用 `compose up` 的声明发现与 `-e` 替换：`dir/.appkeeper.toml` 不向上查找、`-f` 任意文件名、`${NAME}`/`${NAME:-default}`/`$$` 规则一致；验证：单测覆盖缺省发现、`-f`、找不到文件的错误路径、四种占位符形态
- [x] 1.6 内存渲染运行定义与 `name` 处理：相对路径按声明目录转绝对；`command` 按既有词法拆分并解析首 token；把声明的 `[app] name`（有则用）否则目录名作为渲染入口的名称参数，不比对目录名；验证：单测断言渲染结果与 `compose up` 一致且不产生文件；声明 `name = "shop"` 而目录名为 `shop-dev` 时照常运行
- [x] 1.7 `depends_on` 限定在本次声明内：引用未知程序时以校验错误拒绝；验证：单测断言错误信息点名未知依赖、退出 2

## 2. 启动形态与前台编排器

- [x] 2.1 给 `ManagedProgram` 增加启动形态参数（守护 / dev 直通 / dev 前缀）：输出接管方式、进程组归属、停止方式；守护为缺省，守护路径行为不变；验证：`cargo test -p appkeeper` 既有测试全绿；新增单测断言直通形态下停止向 pid 发信号而非 `killpg`
- [x] 2.2 `ManagedProgram` 暴露最后一次退出的数值码与是否被信号终止；验证：单测覆盖正常退出、信号终止、尚未退出三种取值
- [x] 2.3 新增 `src/foreground.rs`：从运行定义构建程序集合，声明里的每个程序都启动（含 `restart = "no"`），按 `priority` 与 `depends_on` 拓扑排序；被依赖程序未进入 `running` 前保持等待；验证：集成测试用短命令断言启动顺序，并断言没有任何 `restart` 字段的声明照常启动
- [x] 2.4 启动判定与重启策略复用 `ManagedProgram`，不复制策略；验证：集成测试覆盖 `no` 退出后不重启、`on-failure` 按退出码重启、`always`、`unless-stopped` 四种
- [x] 2.5 健康检查：复用 `src/health.rs` 的探测与节奏字段；连续失败标记 unhealthy，`restart_on_unhealthy = true` 触发重启；验证：集成测试用脚本化 TCP/HTTP 探针断言 unhealthy 事件与重启
- [x] 2.6 fatal 收口：任一程序 fatal 或依赖不可用时，按启动逆序停止其余程序并返回退出码 1；验证：集成测试两条路径
- [x] 2.7 边界硬约束：不写 `app_dir` / `state_dir` / `log_dir`，不读写用户停止记录，不联系 daemon；验证：集成测试在运行前后对三个目录做文件清单对比，并在 daemon 离线状态下跑通

## 3. 输出

- [x] 3.1 单程序 stdio 直通：子进程 stdout/stderr 继承 `ak dev` 的 stdio，不转发、不加前缀，子进程留在终端前台进程组；验证：集成测试断言 TTY 判定为真（或伪终端下）且无前缀
- [x] 3.2 多程序行前缀：两路输出按行转发，`[<name>] ` 前缀；残留行在退出时 flush；验证：集成测试断言交错行前缀与不截断
- [x] 3.3 生命周期事件写 stderr（starting/running/exited/restarting/unhealthy/stopping），不混入 stdout；验证：集成测试分别捕获两路输出断言归属
- [x] 3.4 自定义 action 与日志字段忽略：声明含 action 或 `log` 表时各在 stderr 提示一次，不执行 action、不创建日志文件；验证：集成测试断言 action 未执行、无日志文件、提示各出现一次

## 4. 信号与退出码

- [x] 4.1 信号捕获：Unix SIGINT/SIGTERM/SIGQUIT/SIGHUP、Windows Ctrl+C/Ctrl+Break；触发逆序优雅停止，全部回收后退出 130；验证：集成测试发送 SIGTERM/SIGINT 断言停止顺序与退出码
- [x] 4.2 幂等停机：重复信号不重复停止、不缩短 `stop_timeout`、不升级为立即强杀；验证：集成测试在等待窗口内连发两次信号
- [x] 4.3 强杀兜底：程序忽略优雅信号时，超时后强杀（直通形态按子进程 pid，其余按进程组 / 作业对象），不遗留受管子进程；验证：集成测试启动忽略 TERM 的脚本并断言子进程消失
- [x] 4.4 退出码矩阵：配置/用法 2、fatal 1、单程序透传（信号终止为 128+信号号）、多程序任一非期望码 1、全部期望码 0、信号停机 130，不产生 3；验证：集成测试逐项断言，含单程序退出 3 → `ak dev` 退出 3、被 SIGKILL → 137
- [x] 4.5 帮助与示例：顶层 help 增加 `ak dev` 一行，首句说明在本终端前台运行、无守护、以当前用户，并说明与 `ak compose up` 的区别；验证：`ak --help` 输出断言

## 5. 测试、文档与收尾

- [x] 5.1 单元测试：声明装载、占位符、渲染、`name` 处理、依赖校验、root 拒绝判定、退出码汇总；验证：`cargo test --workspace` 新增用例通过
- [x] 5.2 集成测试：单程序直通、多程序前缀、排序、重启、健康、信号停机、退出码矩阵、零落盘；验证：新增测试文件在 `cargo test --workspace` 中稳定通过（无网络、无固定端口）
- [x] 5.3 `xtask e2e`：增加 `ak dev` 场景（临时目录写声明 → 前台跑 → SIGTERM → 断言 130 与零产物；无 `restart` 的声明照常启动；单程序退出码透传；root 拒绝），纳入既有清理；验证：`cargo run -p xtask -- e2e` 通过
- [x] 5.4 文档：README 动词表与 AGENTS.md 的 CLI 段各补 `ak dev`，说明与 `compose up` 的分工、只以当前用户运行、`restart = "no"` 在本模式的含义；验证：文档中的命令可直接复制执行
- [x] 5.5 兼容性回归：`daemon` / `compose` / `run` / `ps` / `validate` 行为不变；验证：既有测试与 `cargo run -p xtask -- e2e` 全绿
- [x] 5.6 收尾：`openspec validate add-foreground-run --strict` 通过；实现与 delta 规范逐条对齐，无未实现 SHALL；验证：校验命令输出与人工对账记录
