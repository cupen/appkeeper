# Spec Delta

## MODIFIED Requirements

### Requirement: dev 命令与声明发现

`ak dev [dir]` SHALL 以 app 声明文件为唯一事实源，在当前终端前台运行声明的整组
程序。`dir` 缺省为 `.`；只在 `dir` 下查找 `appkeeper.toml`，MUST NOT 向上级目录
递归。`-f/--file <路径>` SHALL 显式指定声明文件（文件名不限）。找不到声明文件时
SHALL 以退出码 2 报错并列出查找过的路径，不启动任何进程。

`-e/--env NAME=VALUE`（可重复）SHALL 在解析前替换声明中的占位符，规则与
`compose up` 一致：`${NAME}`、`${NAME:-default}`、`$$`；未传值且无默认值的
`${NAME}` 与 `${program.<名>.<字段>}` 等运行期变量 SHALL 原样保留。

声明的渲染 SHALL 在内存中完成，MUST NOT 写入注册记录或任何快照文件：相对路径
（如 `work_dir`）以声明文件所在目录为基准解析为绝对路径；`command` 单行按 shell
词法拆分为 argv（不经过 shell），首 token 为裸命令名时按提交方环境解析为绝对
路径；`command` 与显式 `args` 互斥的既有校验不变。

`ak dev` SHALL 只接受 `-f/--file`、`-e/--env` 与 `-v/--verbose`（可重复）三类专有
旗标（全局 `-c` 除外）。注册与内容微调旗标（`--name`、`--desc`、`--force`、
`--json`、`--restart`、`--priority` 等）SHALL 以未知参数用法错误拒绝（退出码 2）。
`depends_on` SHALL 只允许引用本次声明内的程序，引用声明外程序时 SHALL 以校验错误
拒绝。

应用名不参与前台运行（无注册）：`[app]` 仅作为程序字段的默认值层，其 `name` /
`desc` SHALL 不影响运行；`name` MUST NOT 与目录名或文件名比对（那是注册记录的
规矩）。

#### Scenario: 缺省目录发现并运行

- **WHEN** 当前目录有含一个 `[program.api]` 的 `appkeeper.toml`，执行 `ak dev`
- **THEN** 该程序被前台启动，其输出出现在当前终端，`ak dev` 持续运行直到程序退出
  或收到信号

#### Scenario: -f 指定任意文件名

- **WHEN** 执行 `ak dev -f /opt/shop/dev.toml`，该文件含合法 app 声明
- **THEN** 声明被装载并前台运行，MUST NOT 要求文件名为 `appkeeper.toml`

#### Scenario: 找不到声明文件

- **WHEN** 在没有任何 `appkeeper.toml` 的目录执行 `ak dev` 或 `ak dev ./empty`
- **THEN** 以退出码 2 报错并列出查找过的路径，不启动任何进程

#### Scenario: -e 替换声明占位符

- **WHEN** 声明含 `${PORT}`、`${MODE:-dev}` 与 `${HOME}`，执行 `ak dev -e PORT=8080`
- **THEN** 子进程环境/参数中 `${PORT}` 为 `8080`、`${MODE:-dev}` 为 `dev`，
  `${HOME}` 原样保留，且变量值不写入任何文件

#### Scenario: 声明的 name 与目录名不同照常运行

- **WHEN** 目录 `shop-dev` 下的声明写 `[app] name = "shop"`，执行 `ak dev shop-dev`
- **THEN** 声明照常装载并运行，MUST NOT 因 `name` 与目录名不一致而拒绝

#### Scenario: 内容与注册旗标被拒绝

- **WHEN** 执行 `ak dev --restart always` 或 `ak dev --name web`
- **THEN** 以退出码 2 报未知参数，不启动任何进程

#### Scenario: 依赖引用声明外程序被拒绝

- **WHEN** 声明的某程序 `depends_on = ["other"]`，而本次声明中没有名为 `other`
  的程序
- **THEN** 以退出码 2 报校验错误并指明未知依赖，不启动任何进程

## ADDED Requirements

### Requirement: dev 启动失败诊断

`ak dev` SHALL 在程序启动失败时默认打印具体原因，不依赖任何旗标：spawn 失败
（工作目录不存在、exec 失败、身份切换失败等）SHALL 在失败转移行附带错误文本；
子进程在 `startsecs` 内退出时 SHALL 附带 exit code 或 signal；进入 fatal 时 SHALL
附带最后一次失败原因。子进程自身 stdout/stderr 的转发规则不变。

#### Scenario: spawn 失败给出错误文本

- **WHEN** 声明写 `work_dir = "/nonexistent/dir"` 且 `startretries = 1`，执行
  `ak dev`
- **THEN** 输出含 `[<程序名>] restarting (spawn error:` 与带同一原因的 fatal 行，
  不出现子进程输出，退出码为 1

#### Scenario: startsecs 内退出给出 exit code

- **WHEN** 声明写 `command = "sh"`、`args = ["-c", "exit 3"]`、`startsecs = 0.5`，
  执行 `ak dev`
- **THEN** 失败转移行含 `exit code 3`，进入 fatal 后退出码为 1

### Requirement: dev verbose 日志

`ak dev` SHALL 接受可重复的 `-v/--verbose`：未给时保持现有输出、不初始化内部
日志；`-v` SHALL 启用 info 级生命周期日志（启动 PID、重试、退出原因）；`-vv` 及
以上 SHALL 启用 debug 级（含解析后的 command / args / work_dir）。设置了
`RUST_LOG` 时 SHALL 启用日志并以其过滤串为准。`-v` MUST NOT 写入进程环境（避免
子进程继承日志设置），`ak dev` MUST NOT 写任何日志文件。

#### Scenario: -v 打开生命周期日志

- **WHEN** 执行 `ak dev -v`，声明含一个正常启动的程序
- **THEN** stderr 含内部生命周期日志（如 `program[<名>] starting (pid`），程序
  输出与退出码与未加 `-v` 时一致

#### Scenario: -vv 打印 spawn 计划

- **WHEN** 执行 `ak dev -vv`
- **THEN** stderr 含 debug 级 spawn 计划（command / args / work_dir），便于核对
  解析结果

#### Scenario: RUST_LOG 无需 -v 也生效

- **WHEN** 设置 `RUST_LOG=debug` 且执行不带 `-v` 的 `ak dev`
- **THEN** 内部日志按 `RUST_LOG` 输出，且 `RUST_LOG` 指定的过滤串优先于 `-v`

#### Scenario: verbose 不落盘、不污染子进程环境

- **WHEN** 执行 `ak dev -v`
- **THEN** 声明目录与 `app_dir` / `state_dir` / `log_dir` 无新增文件，子进程环境
  不含由 `-v` 注入的 `RUST_LOG`
