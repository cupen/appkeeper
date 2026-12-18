# Spec Delta

## MODIFIED Requirements

### Requirement: dev 模式的入口按能力收敛

控制台前端 SHALL 在启动时读取 `/api/mode`（免凭据），并按 `mode` 收敛界面：
`dev` 模式 MUST 只展示该宿主实际支持的能力；`daemon` 模式行为不变。模式探测失败
或未知值 SHALL 按 `daemon` 处理，MUST NOT 因探测失败而隐藏功能。

`dev` 模式下界面 SHALL：

- 保留单程序启停/重启按钮、列表行快捷操作与自定义动作入口（含动作结果面板）；
- 隐藏 App 与散装程序移除入口，以及 pending 变更提示与 apply 操作；
- 显示可见的 `DEV` 标识；
- 进程详情的日志区域 SHALL 展示与守护模式相同的日志查看器（out/err 切换、tail、
  follow），MUST NOT 显示「dev 模式不采集程序输出」的说明，也 MUST NOT 增加 dev
  专属提示或修饰。

凭据失效提示 SHALL 指向从 `ak dev` 终端重新获取 URL（或重启 `ak dev`），MUST NOT
提示执行 `ak webui`。

#### Scenario: dev 模式开放程序控制

- **WHEN** 控制台以 dev 宿主加载，某程序运行中
- **THEN** 页面展示启停/重启按钮、行快捷操作与自定义动作入口，点击后发出写请求
  并展示结果

#### Scenario: dev 模式隐藏注册表操作

- **WHEN** 控制台以 dev 宿主加载
- **THEN** 页面不出现移除应用/程序、pending 与 apply 入口，点击区域也不发起对应
  请求

#### Scenario: dev 模式标注与日志说明

- **WHEN** 进入 dev 模式的控制台并打开某程序详情
- **THEN** 页面含 `DEV` 标识，日志区域显示与 daemon 模式相同的日志查看器，
  不出现「dev 模式不采集程序输出」的说明

#### Scenario: dev 日志查看器可用

- **WHEN** dev 模式下某程序已有 stdout/stderr 输出，用户在详情页切换流派并跟随
- **THEN** 可分别查看 out 与 err 的历史行，follow 状态随新输出追加行

#### Scenario: dev 模式凭据提示

- **WHEN** dev 模式下本地存储的 token 已失效
- **THEN** 凭据门提示从 `ak dev` 终端重新获取 URL 或重启 `ak dev`，不提示
  `ak webui`

#### Scenario: daemon 模式不受影响

- **WHEN** `/api/mode` 返回 `daemon` 或请求失败
- **THEN** 启停、移除、apply 与日志查看等既有入口照常展示
