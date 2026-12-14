# Spec Delta

## MODIFIED Requirements

### Requirement: dev 控制台旗标与浏览器打开

`ak dev` SHALL 默认尝试用系统默认浏览器打开控制台 URL；打开失败 SHALL 只告警，
MUST NOT 改变程序运行、退出码或控制台可用性。`--no-webui` SHALL 完全关闭控制台
（不监听、不打印 URL、不打开浏览器）；`--no-open` SHALL 仍然伺服并打印 URL，但
MUST NOT 打开浏览器，也 MUST NOT 输出未打开原因的提示。默认模式下未检测到图形会话时
SHALL 跳过打开、保留 URL 输出，并在终端给出一行说明未打开原因的提示；该提示 MUST NOT
启动任何 launcher，MUST NOT 改变程序运行与退出码。浏览器启动命令的跨平台契约见
`control-plane`「浏览器启动命令的跨平台契约」。

#### Scenario: --no-webui 完全关闭

- **WHEN** 执行 `ak dev --no-webui`
- **THEN** 不监听任何端口、不打印控制台 URL、不启动浏览器，程序行为与既有 dev 一致

#### Scenario: --no-open 只伺服

- **WHEN** 执行 `ak dev --no-open`
- **THEN** 终端仍打印可用 URL，但 MUST NOT 启动浏览器

#### Scenario: 浏览器打开失败只告警

- **WHEN** 默认浏览器启动命令失败
- **THEN** 终端输出告警与 URL，程序继续运行，退出码不受影响

#### Scenario: 无图形会话时说明原因

- **WHEN** Linux 环境下 `DISPLAY` 与 `WAYLAND_DISPLAY` 均未设置，执行不带
  `--no-open` / `--no-webui` 的 `ak dev`
- **THEN** 终端仍打印带 token 的控制台 URL，并另给出一行提示说明未检测到图形会话、
  未打开浏览器；不启动任何 launcher，程序继续运行，退出码不受影响
