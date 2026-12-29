`Dockerfile` 构建 Rust 版镜像，包含服务端和 Vue 控制台，暴露 8080 与 2280。运行时需要可访问的 MySQL 8.0.19 以上版本。在仓库根目录执行：

```bash
docker build -f docker/Dockerfile -t cat .
docker run -d --name cat -p 2280:2280 -p 8080:8080 -v cat-logview:/data/logview \
  -e CAT_DATABASE_URL=mysql://cat:cat@10.0.0.2:3306/cat -e CAT_ADVERTISE_IP=10.0.0.5 cat
```

- `CAT_ADVERTISE_IP` 填客户端能访问到的宿主机 IPv4，否则客户端会连到 `127.0.0.1`。
- 两个端口映射到宿主机时不要改号，因为客户端按服务端下发的端口连接。要换端口就改 `CAT_TCP_PORT` 和 `CAT_HTTP_PORT`。
- Logview 存在 `/data/logview`，容器以 uid 10001 运行。挂载宿主机目录时，要让这个 uid 能写。
- 多节点部署时，每个容器设置不同的 `CAT_NODE_ID`，并把 `CAT_NODE_URL` 设为其他节点能访问的地址。
- 镜像自带健康检查，等同于执行 `cat-server healthcheck`。正常停机最多约 8 秒，不要把 `docker stop` 的等待时间调到 10 秒以下。
- 构建上下文由 `Dockerfile.dockerignore` 限定为 `cat-rs` 和 `cat-ui`。

其余环境变量见根目录 [README](../README.md)。Java 版镜像在 [`master`](https://github.com/ideap/cat/tree/master) 分支构建。
