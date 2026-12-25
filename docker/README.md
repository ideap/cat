`rust.Dockerfile` 构建 Rust 版单机镜像，包含服务端和 Vue 控制台，暴露 8080 与 2280。运行时需要可访问的 MySQL 8.0.19 以上版本。在仓库根目录执行：

```bash
docker build -f docker/rust.Dockerfile -t cat-rs .
docker run -d --name cat-rs -p 2280:2280 -p 8080:8080 -v cat-logview:/data/logview \
  -e CAT_DATABASE_URL=mysql://cat:cat@10.0.0.2:3306/cat -e CAT_ADVERTISE_IP=10.0.0.5 cat-rs
```

- `CAT_ADVERTISE_IP` 填客户端能访问到的宿主机 IPv4，否则客户端会连到 `127.0.0.1`。
- 两个端口映射到宿主机时不要改号，因为客户端按服务端下发的端口连接。要换端口就改 `CAT_TCP_PORT` 和 `CAT_HTTP_PORT`。
- Logview 存在 `/data/logview`，容器以 uid 10001 运行。挂载宿主机目录时，要让这个 uid 能写。
- 镜像自带健康检查，等同于执行 `cat-server healthcheck`。正常停机最多约 8 秒，不要把 `docker stop` 的等待时间调到 10 秒以下。

其余环境变量见根目录 [README](../README.md)。

`Dockerfile` 是 Java 版的旧镜像，通过 `SPRING_DATASOURCE_URL`、`SPRING_DATASOURCE_USERNAME`、`SPRING_DATASOURCE_PASSWORD` 配置数据库。删除 `cat-server` 时会一起删除。
