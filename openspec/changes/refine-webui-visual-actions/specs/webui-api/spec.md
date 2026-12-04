## ADDED Requirements

### Requirement: Web 自定义动作端点

控制台 SHALL 提供 `POST /api/programs/{name}/actions/{action}`，经与控制面 `POST /v1/programs/{name}/actions/{action}` 相同的执行路径运行程序声明的自定义动作：同步等待至完成或超时，同一程序的同一名动作互斥、不排队，结果结构与错误语义（未知程序或动作 404、动作已在运行 409、超时在结果体中标记）与控制面端点同构。Web 端点 MUST NOT 自行拼装命令、改写超时或绕过互斥。配置了 Web 凭据时，该端点 SHALL 与既有 `/api` 写操作一样要求有效会话。程序投影 SHALL 携带动作清单与结构化的上次退出信息（定义见 `control-plane`「程序投影的动作清单与退出信息」），`/api/overview`、`/api/programs*` 与 WS 帧同源。

#### Scenario: Web 动作与控制面同构

- **WHEN** 对同一程序的同一动作分别经 `/api/programs/{name}/actions/{action}` 与 `/v1/programs/{name}/actions/{action}` 触发
- **THEN** 两者返回同构的结果（程序、动作、退出码、耗时、是否超时、输出尾部）

#### Scenario: Web 动作互斥

- **WHEN** 同一动作运行中再次经 Web 端点触发
- **THEN** 返回 409 与「已在运行」的原因，动作未重复执行

#### Scenario: Web 动作要求会话

- **WHEN** Web 配置了 auth_token，未持有效会话请求该端点
- **THEN** 返回 401，动作未执行

#### Scenario: 未知动作

- **WHEN** 经 Web 端点触发程序未声明的动作名
- **THEN** 返回 404 与原因，不执行任何命令

#### Scenario: 投影携带动作清单

- **WHEN** 请求 `GET /api/overview` 与 `GET /api/programs/{name}`
- **THEN** 程序条目含与控制面一致的 `actions`、`last_exit_code` 与 `last_exit_signal`
