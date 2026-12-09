# Spec Delta

## MODIFIED Requirements

### Requirement: 自定义动作执行契约

自定义动作 SHALL 以 program 名义在控制台宿主的进程内执行：命令字符串经平台
shell（unix `/bin/sh -c`，Windows `cmd /C`）执行，多行命令整体作为 shell 脚本
文本；执行前 appkeeper SHALL 完成 `${...}` 内置变量替换，shell MUST NOT 接触到
`${program.…}` 语法的原文。动作子进程的工作目录 SHALL 缺省为所属程序的
work_dir。动作 SHALL 在独立于宿主巡检循环的工作线程执行（守护宿主与 dev 宿主
都运行同一 Supervisor 巡检循环），巡检循环 MUST NOT 被动作阻塞。stdout/stderr
SHALL 被捕获：完整输出写入宿主日志（守护宿主写入 daemon 日志；dev 宿主写入
进程日志，`ak dev -v` 时可见），调用响应携带截断的输出尾部。调用方同步等待至
动作结束或超时：正常结束返回退出码与耗时；超时 SHALL 终止动作进程树并返回超时
错误。同一 program 的同一动作 SHALL 互斥：执行中再次调用返回冲突错误，不排队。
对处于停止状态的程序 SHALL 允许执行动作（此时 `pid` 变量替换为空串）。动作执行
MUST NOT 进入状态投影（StatusDoc）；动作结果仅通过调用响应与宿主日志呈现。

守护宿主下，动作内可链式调用 `ak` 控制命令并经控制面生效。dev 宿主不提供控制面
（不监听控制 socket、不伺服 `/v1`），动作 MUST NOT 依赖 `ak` 控制命令，需要重启
SHALL 使用控制台的重启入口；dev 宿主下 `${daemon.pid}` SHALL 解析为 `ak dev`
进程 pid，其余 `${daemon.*}` SHALL 解析为空串。

#### Scenario: 变量替换后经 shell 执行

- **WHEN** 执行声明为 `command = "curl -fsS http://127.0.0.1:8080/flush?pid=${program.api.pid}"` 的动作
- **THEN** 变量在 spawn 前替换为实际值，命令经平台 shell 执行，退出码与输出尾部返回给调用方

#### Scenario: 超时终止动作进程树

- **WHEN** 动作命令运行超过其 timeout
- **THEN** 动作进程树被终止，调用方收到超时错误，宿主巡检循环全程不受阻塞

#### Scenario: 同动作互斥

- **WHEN** 同一程序的同名动作已在执行中再次发起调用
- **THEN** 返回冲突错误（API 409 / CLI 退出码 1），原执行不受影响，不产生排队

#### Scenario: 动作中链式调用控制命令

- **WHEN** 守护宿主上的动作命令包含 `ak restart <程序名>`（如
  `command = "cargo install --path . && ak restart api"`）
- **THEN** 该调用经本地控制面 API 生效（CLI 自行从 daemon 配置读取连接与鉴权
  信息），动作以自身命令的退出码结束，重启结果记录于 daemon 日志

#### Scenario: 对已停程序执行动作

- **WHEN** 对 stopped 程序执行引用 `${program.<n>.pid}` 的动作
- **THEN** 动作正常执行，pid 变量替换为空串，可从输出观测替换结果

#### Scenario: dev 宿主执行自定义动作

- **WHEN** `ak dev` 宿主上控制台执行声明动作 `build = "cargo build"`，随后点击
  重启
- **THEN** 动作在同一条执行路径上运行并返回退出码与输出尾部，巡检循环期间照常
  推送状态；重启后程序运行新构建的产物，动作命令 MUST NOT 需要联系守护进程
