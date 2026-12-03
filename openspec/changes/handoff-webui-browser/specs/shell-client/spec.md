## MODIFIED Requirements

### Requirement: open 与控制台引导 token 一致

shell 的 `open` 命令 SHALL 与 `ak webui` 共用同一控制台打开实现：经控制面 `GET /v1/webui` 读取控制台状态与（`auth == "auto"` 时的）引导 token，探测可达性后调用系统默认浏览器。auto 模式下 URL SHALL 携带 `?token=<token>`；固定 token 模式 MUST NOT 携带。控制台不可达时 shell SHALL 维持既有提示（含启用方式）且不启动浏览器，shell 不退出。该命令 MUST NOT 修改配置或启停受管程序。浏览器启动的提权交还规则与 `ak webui` 相同（见 `control-plane`「控制台打开命令」）：shell 经提权启动时，浏览器 SHALL 以调用者身份在其图形会话中打开，MUST NOT 以 root 身份启动。

#### Scenario: auto 模式下 open 携带引导 token

- **WHEN** 控制台以 auto 模式可达，shell 中输入 `open`
- **THEN** 浏览器打开的控制台地址含 `?token=<token>`，shell 不退出

#### Scenario: 固定 token 模式不带 token

- **WHEN** 控制台配置了固定 `auth_token`，shell 中输入 `open`
- **THEN** 打开的控制台地址不含 `?token=`，shell 不退出

#### Scenario: open 在控制台未启动时

- **WHEN** 控制台未伺服且 shell 中输入 `open`
- **THEN** 输出"webui 未启动"的提示（含启用方式），不启动浏览器，shell 不退出

#### Scenario: 经 sudo 启动的 shell 中 open

- **WHEN** 普通用户在图形会话的终端里经 sudo 进入 shell 并输入 `open`
- **THEN** 浏览器以该用户身份在其桌面会话中打开控制台地址，shell 不退出
