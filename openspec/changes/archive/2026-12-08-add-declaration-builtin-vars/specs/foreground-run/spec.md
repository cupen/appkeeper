# Spec Delta

## ADDED Requirements

### Requirement: dev 声明内置变量

`ak dev` SHALL 在解析声明前替换三个内置变量：`CURDIR`（声明文件所在目录的绝对路径）、`PWD`（运行 `ak dev` 时的进程工作目录的绝对路径）、`USER`（调用者用户名：unix 取 `USER` 或 `LOGNAME`，Windows 取 `USERNAME`）。内置值充当默认值，`-e/--env` 显式传入的同名值 SHALL 覆盖内置值；运行环境取不到 `PWD` / `USER` 时该名字 SHALL 不注入，按未知变量原样保留。这三个名字不受「未传值且无默认值的 `${NAME}` 原样保留」规则约束。

#### Scenario: 内置变量替换声明占位符

- **WHEN** 声明位于 `/opt/shop/dev.toml`，同目录存在可执行文件 `debug/sebas`，声明
  写 `command = "${CURDIR}/debug/sebas"` 与 `work_dir = "${PWD}"`，在 `/tmp` 执行
  `ak dev -f /opt/shop/dev.toml`
- **THEN** 程序以 `/opt/shop/debug/sebas` 启动且工作目录为 `/tmp`（`CURDIR` 取声明
  文件所在目录，`PWD` 取运行 `ak dev` 时的进程工作目录）

#### Scenario: -e 覆盖内置变量

- **WHEN** 声明写 `command = "${CURDIR}/bin/web"`，执行 `ak dev -e CURDIR=/srv/other`
- **THEN** 程序以 `/srv/other/bin/web` 启动（显式传值优先于内置值）

#### Scenario: USER 取调用者

- **WHEN** 声明写 `[program.web.env] OWNER = "${USER}"`，当前用户为 `alice`，执行
  `ak dev`
- **THEN** 子进程环境 `OWNER=alice`（调用者用户名，不取程序 `user` 字段的运行身份）
