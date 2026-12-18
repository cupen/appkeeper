# tests/env — 环境派生说明

本仓库没有独立部署编排（CLI + 守护进程），验收环境直接派生自既有验收定义：

- 镜像定义：`docker/Dockerfile.test`（`appkeeper-test:latest`，`--build-arg REGION=global|cn`）
- 构建/运行入口：`scripts/docker-test.sh`
- 容器内阶段：`docker/entrypoint.sh`（test / webui / e2e / bench）

`tests/run.py` 用同一镜像跑四层（unit → release build → integration → e2e），
只把项目命名空间指到 `tests-appkeeper`、`target/` 换成命名卷。

不在此复制 Dockerfile：生产定义一变，派生环境跟进，避免两份定义漂移。
