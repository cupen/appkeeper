# Web 控制台凭据配置

开启与打开方式见 README「命令速查 · Web 控制台」。本文讲凭据配置。

`webui.auth_token` 的生效值缺省是保留字 `auto`：守护进程每次启动随机生成
token（仅存内存，不落盘、不写日志），`ak webui` 打开并打印带引导 token 的
完整 URL，前端换票后 token 即从地址栏移除并存入浏览器本地存储，用于会话
过期后的静默续票。

改用固定 token：

```bash
ak config --set webui.auth_token="$(openssl rand -hex 24)" && ak config --reload
ak config --delete webui   # 删段 = 关闭
```

固定 token 模式下 URL 不带 token，由页面凭据门输入。控制台不存在免鉴权
模式；`ak webui` 守护离线时退出 3、控制台未启用/未伺服时退出 1 并给出修复
命令。
