# CAT

CAT 是实时应用监控平台。本仓库当前实现是单机版：Java 21 + Spring Boot 服务端，Vue + TypeScript 控制台，并保留 `lib/java` 与 `lib/python` 客户端。

## 这一版做什么

- 客户端经 TCP `2280` 上报。服务端解码 `NT1`、`NM1`，并保留 Python 文本编码器使用的 `PT1`。
- Java 客户端通过 `/cat/s/router?op=xml` 拉取路由；Python 客户端通过 `/cat/s/router?op=json` 拉取带 `kvs` 的 JSON 路由。对外 HTTP `8080` 会兼容 Python 客户端发出的非标准请求行和 `Host` 头。缺少本地 `client.xml` 时，Java 客户端还可请求 `/cat/s/launch`。
- 按小时聚合 Transaction、Event、Problem、Heartbeat 和业务指标，写入 MySQL。客户端预先合并的数据（`@次数;失败数;...`）按实际次数统计。
- Logview 落本地磁盘，可按 `messageId` 回看。目录和文件由 `messageId` 里的小时和应用名决定。
- 控制台提供上述报表、Logview 和运行配置。业务指标目前只有接口：`GET /api/reports/business?domain=...&period=...`。

报表每 5 秒落库一次，只写有变化的小时。重启后会先合并数据库里已有的数据再写回，正常停机会先收完在途消息再落库。同一个库只能有一个 `cat-server` 写入。启动时会自动把旧库的应用名列改成区分大小写，数据库账号需要 `ALTER` 权限。

采样率必须在 0.000001 到 1 之间，配置里的非法值会被拒绝；采样率为 0 会让 Python 客户端崩溃。

报表 JSON 仍保留在 `hourly_report` 中，后续可以由 Prometheus 等外部系统采集。本仓库不再内置告警。

## 这一版不包含

- 内置邮件 / 短信 / 微信告警
- Prometheus exporter
- HDFS
- 天 / 周 / 月历史报表
- 多节点集群
- 根目录旧版 `cat-client`（服务端已不再依赖它）

## 启动

要求：JDK 21、Maven 3.8+、Node.js 20+、MySQL 8。`lib/java` 仍按 Java 8 字节码编译，可在 JDK 21 下构建。

```bash
mysql -ucat -pcat < script/CatApplication.sql
cd cat-ui && npm install && npm run build
cd ../cat-server && mvn -f ../pom.xml -pl cat-server -am package
java -jar cat-server/target/cat-server-5.0.0-SNAPSHOT.jar
```

默认连接 `127.0.0.1:3306/cat`，账号 `cat/cat`。控制台和客户端路由走 `http://127.0.0.1:8080/`，进程内部 HTTP 在 `8081`，采集端口是 `2280`。小时报表按服务端 JVM 时区切分。

客户端 `client.xml` 示例：

```xml
<?xml version="1.0" encoding="utf-8"?>
<config mode="client">
    <servers>
        <server ip="127.0.0.1" port="2280" http-port="8080"/>
    </servers>
</config>
```

Java 客户端见 [lib/java](lib/java)，Python 客户端见 [lib/python](lib/python)。

## 模块

- `cat-server`：收包、小时报表、本地 Logview、路由 HTTP、查询 API
- `cat-ui`：Vue + TypeScript 控制台
- `lib/java`、`lib/python`：现有客户端
- `script/CatApplication.sql`：MySQL 表结构

## License

Apache 2.0
