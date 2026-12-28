# CAT

CAT 是实时应用监控平台。**这个分支（`rust`）是 Rust 版后端，Java 版在 [`master`](https://github.com/ideap/cat/tree/master) 分支。** Rust 版还没有切换上线，目前线上用的仍是 `master` 的 Java 版。

本分支包含 Rust 服务端 `cat-rs`、Vue + TypeScript 控制台 `cat-ui`，以及 Java 客户端。控制台和 Java 客户端与 Java 版相同，换后端不用改。已部署的 Python 服务仍按原协议上报。

## 这一版做什么

- 客户端经 TCP `2280` 上报，服务端解码 `NT1` 和 `PT1`。`PT1` 是 Python 文本编码器使用的格式。
- HTTP `8080` 提供控制台、查询接口和客户端路由，兼容 Python 客户端的非标准请求。
- 按小时聚合 Transaction、Event、Problem、Heartbeat 和业务指标，写入 MySQL。客户端预先合并的数据按实际次数统计。
- 业务指标是客户端 `logMetricForCount`、`logMetricForDuration` 等上报的数据。目前只有接口，控制台没有页面：`GET /api/reports/business?domain=...&period=...`。
- Logview 压缩后存本地磁盘，可按 `messageId` 回看，默认保留 24 小时。
- 报表每 30 秒落库一次，只写有变化的小时。重启后先合并数据库里已有的数据，不会覆盖。

不包含内置告警、Prometheus exporter、HDFS、天 / 周 / 月报表、多节点集群和登录。

## 启动

需要 Rust 1.100.1（`cat-rs/rust-toolchain.toml` 会让 rustup 自动安装）、Node.js 20 以上和 MySQL 8.0.19 以上。

先建库和账号，表由服务端启动时创建：

```sql
CREATE DATABASE cat;
CREATE USER 'cat'@'%' IDENTIFIED BY 'cat';
GRANT ALL ON cat.* TO 'cat'@'%';
```

再构建控制台并启动服务端：

```bash
(cd cat-ui && npm ci && npm run build -- --outDir ../cat-rs/web --emptyOutDir)
cd cat-rs && cargo build --release -p cat-server
CAT_ADVERTISE_IP=10.0.0.5 ./target/release/cat-server
```

构建控制台必须带 `--outDir ../cat-rs/web --emptyOutDir`。`cat-ui/vite.config.ts` 的默认输出目录仍是 `master` 上 Java 版的目录，本分支没有它，`.gitignore` 已忽略误生成的目录。

控制台在 `http://127.0.0.1:8080/`。用容器运行见 [docker/README.md](docker/README.md)。

### 部署前必读

- **`CAT_ADVERTISE_IP` 必须设成客户端能访问的 IPv4 地址**，不能填域名。服务端会把它下发给客户端，默认的 `127.0.0.1` 只适合本机试用。
- **同一个库只能有一个服务端写入**。两个进程同时写会互相覆盖报表，Java 版和 Rust 版也不能同时连一个库。
- **Python 客户端启动时，服务端必须可用**。连不上时它会停用采集，直到那个 Python 进程重启。
- **数据库账号需要 `ALTER` 权限**。启动时会把旧库的应用名列改成区分大小写，表很大时会锁表一段时间。
- **接口没有登录**，默认全部放行，请只在内网开放。`CAT_DENIED_PERMISSIONS=config:runtime:update` 可以禁止修改配置。

## 配置

全部用环境变量。值无法解析时服务端拒绝启动，并指出变量名。

| 变量 | 默认值 | 说明 | Java 版的对应配置 |
| --- | --- | --- | --- |
| `CAT_DATABASE_URL` | `mysql://cat:cat@127.0.0.1:3306/cat` | MySQL 地址 | `SPRING_DATASOURCE_*` |
| `CAT_TCP_PORT` | `2280` | 采集端口 | `cat.tcp-port` |
| `CAT_HTTP_PORT` | `8080` | 控制台、接口和路由端口 | `cat.advertise-http-port`，不再需要 `8081` |
| `CAT_ADVERTISE_IP` | `127.0.0.1` | 下发给客户端的 IPv4 地址 | `cat.advertise-ip` |
| `CAT_LOGVIEW_DIR` | `$HOME/cat-data/logview-v2` | Logview 目录，格式与 Java 版不兼容 | `cat.logview-dir` |
| `CAT_LOGVIEW_KEEP_HOURS` | `24` | Logview 保留小时数，1 到 720 | `cat.logview-keep-hours` |
| `CAT_LOGVIEW_BUFFER_MB` | `64` | 等待写盘的 Logview 上限，超出就丢弃并计入 `logviewDropped`，报表不受影响 | 无 |
| `CAT_SAMPLE` | `1.0` | 客户端采样率，0.000001 到 1 | `cat.sample` |
| `CAT_LONG_TRANSACTION_MS` | `1000` | 长事务阈值，毫秒 | `cat.long-transaction-ms` |
| `CAT_FLUSH_INTERVAL_MS` | `30000` | 报表落库间隔，进程崩溃时最多丢这么久的报表 | `cat.flush-interval-ms`，默认 5000 |
| `CAT_REPORT_KEEP_DAYS` | `90` | 小时报表保留天数，`0` 表示不清理 | 无，不清理 |
| `CAT_LATE_HOURS` | `24` | 接受多少小时以内的迟到消息 | 无，不限制 |
| `CAT_TIMEZONE` | `Asia/Shanghai` | 小时报表的时区，只支持与 UTC 相差整小时的时区 | JVM 时区 |
| `CAT_WEB_DIR` | `./web` | 控制台构建产物目录 | 无，打包在 jar 里 |
| `CAT_DENIED_PERMISSIONS` | 空 | 禁用的权限码，逗号分隔 | 无 |
| `RUST_LOG` | `info` | 日志级别 | `logging.level.*` |

对外 IP、采样率、Logview 保留小时数和长事务阈值也可以在控制台修改。改过之后以数据库里的值为准，环境变量不再生效。

`GET /health/live` 表示进程存活，`GET /health/ready` 表示数据库可用。`cat-server healthcheck` 检查后者，可以给没有 curl 的镜像用。

客户端 `client.xml` 示例：

```xml
<?xml version="1.0" encoding="utf-8"?>
<config mode="client">
    <servers>
        <server ip="10.0.0.5" port="2280" http-port="8080"/>
    </servers>
</config>
```

## 与 Java 版的结果差异

- URL 事务的名称会归一化：`/order/12345/pay` 记为 `/order/{num}/pay`。
- 超过 2000 条子消息、被客户端截断成多段的事务只算一次，Java 版每段都算一次。
- 平均耗时 `avg` 保留两位小数，Java 版是整数。另外多了 `line95` 和 `line99`。
- 每个应用每小时最多 100 个类型、每个类型 500 个名称，超出的归入 `OTHERS`。业务指标两版都是最多 1000 项。
- 早于 `CAT_LATE_HOURS` 或晚于当前时间 10 分钟的消息计入 `lost`，不进报表。
- 不支持 `NM1`。仓库里的 Java 客户端不发送它。
- Java 版如果不含 [#12](https://github.com/ideap/cat/pull/12)，还会少算客户端预先合并的次数，也解不出 `PT1`，差异会更大。

## 开发与测试

```bash
cd cat-rs
cargo fmt --check
cargo clippy --workspace --all-targets --locked -- -D warnings
CAT_TEST_DATABASE_URL=mysql://root:root@127.0.0.1:3306/cat_test cargo test --workspace --locked
bash e2e/run.sh
```

- 没设 `CAT_TEST_DATABASE_URL` 时会跳过数据库测试。账号要能建库，因为每个测试都用自己的临时库。
- `e2e/run.sh` 用真实的 Java 客户端以及 NT1、PT1 协议流量做端到端测试，还需要 JDK 21、Maven 和 Python 3，并占用 `2280`、`8080` 端口。它会删除并重建 `cat_e2e` 库，用 `CAT_E2E_DATABASE_URL` 可以换地址。
- 改控制台时，先启动服务端，再在 `cat-ui` 里执行 `npm run dev`，接口会转发到 `8080`。
- `cargo run --release -p cat-tools -- --help` 查看压测、流量镜像、重放和报表对比工具。

## 模块

- `cat-rs/crates/protocol`：客户端协议解码
- `cat-rs/crates/server`：收包、小时报表、Logview、路由和查询接口
- `cat-rs/crates/tools`：压测、镜像、重放、对比工具
- `cat-ui`：Vue + TypeScript 控制台
- [`lib/java`](lib/java)：Java 客户端
- `script/CatApplication.sql`：MySQL 表结构

Java 客户端不在 Cargo 工作区里，要进目录单独构建，生成 `target/cat-client-3.1.0.jar`：

```bash
cd lib/java && mvn -B -DskipTests -Dmaven.javadoc.skip=true package
```

## License

Apache 2.0
