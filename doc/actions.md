# 自定义动作

在程序表下声明动作，经平台 shell 执行（与程序 `command` 的不经 shell 有意
分叉），支持 `${program.<名>.pid}` 等变量替换、`timeout`、同名互斥：

```toml
[program.api.action.flush]
command = "curl -fsS http://127.0.0.1:8000/flush?pid=${program.api.pid}"
```

```bash
ak action api flush        # CLI 透传动作退出码
```

动作同步执行到完成或超时。Web 控制台里有两处入口——程序行 `⋯` / 右键菜单与
进程详情页的动作区——共用一个内联确认步骤（显示动作名与将执行的命令，确认
后才提交）；结果由跨路由保留的全局面板呈现 `程序.动作`、退出结果（成功 /
失败 / 超时）、耗时与输出尾部，同一动作运行中再次触发只提示、不重复执行。

控制面投影携带 `actions`（`name` / `command` / `timeout`，按名排序）与
结构化退出信息（`last_exit_code`、`last_exit_signal`、
`last_exit_duration_secs`、`last_exit_error`），`/v1` 与 `/api` 的动作端点
走同一个执行函数。
