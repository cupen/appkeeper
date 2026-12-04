# 控制面与远程管理

CLI、Web 控制台与外部脚本通过同一控制面操作守护进程：控制端点上的
HTTP/1.1 JSON API（`/v1/*`）。本文讲端点形态、鉴权与排障。

## 端点形态

同一时刻只监听一种，由 daemon 配置的 `[daemon] socket` 决定：

- **本地 IPC**（缺省）：unix socket `/run/appkeeper/<uid>/ak.sock`（socket
  `0600`、父目录 `0700`）；Windows 为命名管道（DACL 限定）。身份由 OS 属主
  强制，无应用层凭据，`Authorization` 头被忽略。
- **TCP**：`socket = "tcp://host:port"`，`auth_token` 必配；除
  `GET /v1/health` 免凭据外，全部要求 `Authorization: Bearer <auth_token>`。
  仅建议用于受信网络或 SSH 隧道。

## 远程操作

远程机器只需一份指向 `tcp://` 端点的配置，之后所有控制命令照常使用：

```bash
ak -c remote-ak.toml ps
```

## 排障

本机 daemon 可直接 curl 控制面：

```bash
curl --unix-socket /run/appkeeper/$(id -u)/ak.sock http://localhost/v1/status
```

## 常用端点

| 方法与路径 | 用途 |
| --- | --- |
| `GET /v1/status` | 全量状态投影（`ak ps --out json` 等价） |
| `GET /v1/pending` | 待应用变更 |
| `GET /v1/programs[/<名>]` | 程序投影 |
| `GET /v1/health` | 存活探针（唯一免凭据路由） |
| `GET /v1/webui` | 控制台运行态与引导 token（`ak webui` 的数据源） |
| `POST /v1/programs/<名>/start\|stop\|restart` | 程序启停 |
| `POST /v1/programs/<名>/signal` | 投递白名单信号 |
| `POST /v1/programs/<名>/actions/<动作>` | 自定义动作 |
| `POST /v1/programs/<名>/remove` | 移除散装程序 |
| `POST /v1/apps/<名>/start\|stop\|restart` | 整组启停（按依赖序） |
| `POST /v1/apps/<名>/remove` | 移除 app（见下） |
| `POST /v1/reload` | 立即重扫配置（`ak config --reload` 等价） |
| `POST /v1/apply` | 应用 pending（`ak apply` 等价） |
| `POST /v1/shutdown` | 停止全部程序并退出 |
| `POST /v1/run`、`/v1/run/commit`、`/v1/run/abort` | ad-hoc 注册（NDJSON 进度流） |
| `POST /v1/compose/up`、`/v1/compose/up/preview` | 声明式整组注册 |

## 移除应用 API

`POST /v1/apps/<名>/remove` 由守护进程原子执行；Web 控制台的
`POST /api/apps/<名>/remove` 走同一执行路径：

- `200`：返回 `{app, config_path, deleted_file, kept_config, programs, applied, result}`，注册记录与内存状态当场清理，无需 apply；
- `404`：未知 app；
- `409`：存在活态程序，消息列出各程序及其状态，并提示先停止；
- `500`：注册记录删除失败。

手工删除注册文件后的 `POST /v1/apply`，若范围内存在活态删除目标，整批拒绝
（409，不执行任何变更）。
