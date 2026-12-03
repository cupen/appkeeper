## ADDED Requirements

### Requirement: 程序沙箱配置

程序 SHALL 支持可选 `sandbox` 表，仅含 `cpu`、`mem`、`file` 三个字段。内联表 `sandbox = { cpu = 2, mem = "100MB", file = [...] }` 与 `[program.<name>.sandbox]` section 写法 SHALL 等价，同一程序 MUST NOT 同时使用两种写法。未知字段 SHALL 按现有配置规则拒绝。首期该表仅支持 `[program.*]` 层，不纳入 `[app]` 或 daemon `[app-default]` 的默认字段合并。

`file` SHALL 是字符串数组，每项为绝对目录路径加 `:r` 或 `:rw` 后缀；目录必须存在且经解析后仍为目录，符号链接、权限和路径可访问性错误 SHALL 在校验时报告。`:r`/`:rw` 之外的权限后缀、空路径、相对路径、文件路径与非法数组类型 SHALL 被拒绝。同一路径出现冲突权限时，以更宽的 `rw` 为准。

`sandbox` 出现在非 Linux 平台 SHALL 被配置加载与校验拒绝，即使为 `sandbox = {}`；错误 MUST 说明该表仅支持 Linux。首期不支持 `filesystem` 别名、网络字段、`deny` 规则、单文件规则、`file` 的字符串简写或自动创建目录。

#### Scenario: 内联表与 section 等价

- **WHEN** 分别加载使用内联 `sandbox = { cpu = 2 }` 与 `[program.demo.sandbox] cpu = 2` 的同义配置
- **THEN** 两者解析出相同的程序沙箱定义与行为

#### Scenario: 未知沙箱字段被拒绝

- **WHEN** 程序声明 `sandbox = { network = [] }` 或 `sandbox = { filesystem = [] }`
- **THEN** 校验失败并指出未知字段，不将未知字段解释为网络或文件隔离

#### Scenario: 文件规则语法校验

- **WHEN** 程序的 `file` 含相对路径、单文件路径、无权限后缀或 `:w` 权限
- **THEN** 校验失败并说明合法形式为存在的绝对目录加 `:r` 或 `:rw`

#### Scenario: 重复路径取更宽权限

- **WHEN** 程序对同一目录同时声明 `:r` 与 `:rw`
- **THEN** 该目录按 `:rw` 生效，不因书写顺序变成只读

#### Scenario: 默认层不合并沙箱

- **WHEN** daemon `[app-default]` 或 `[app]` 表声明 `sandbox`
- **THEN** 校验失败并说明首期只支持 `[program.*]` 的沙箱声明
