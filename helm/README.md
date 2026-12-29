# Helm chart

部署 Rust 版 CAT 服务端（StatefulSet，每个 Pod 一个 Logview 卷），可选带一个 MySQL 8。表结构由服务端启动时创建。

```bash
docker build -f docker/Dockerfile -t registry.example.com/cat:0.1.0 .
docker push registry.example.com/cat:0.1.0
helm install cat ./helm -n cat --create-namespace \
  --set image.repository=registry.example.com/cat --set image.tag=0.1.0 \
  --set replicas=2 --set auth.adminPassword='<密码>'
```

- 客户端把路由地址配成 Service `http://cat.cat.svc:8080`。服务端下发的 TCP 地址是各 Pod 的 IP，客户端需在集群网络内。单副本可设 `advertiseIp`。
- 未指定 `mysql.rootPassword` 时自动生成，升级时沿用。自定义密码请只用字母和数字。
- 使用外部 MySQL：`mysql.enabled=false`，并设置 `existingSecret`（含 `CAT_DATABASE_URL`）。
- 其余 `CAT_*` 变量写在 `env` 下，密码类放进 Secret。使用 `existingSecret` 且开启内置 MySQL 时，Secret 还要有 `MYSQL_ROOT_PASSWORD`。
