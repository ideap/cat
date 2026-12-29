# CAT

CAT 是实时应用监控平台。**这个分支（`rust`）是 Rust 版后端，Java 版在 [`master`](https://github.com/ideap/cat/tree/master) 分支。** Rust 版还没有切换上线，目前线上用的仍是 `master` 的 Java 版。

本分支包含 Rust 服务端 `cat-rs`、Vue + TypeScript 控制台 `cat-ui`，以及 `lib/` 下的多语言客户端。Java 客户端与 `master` 上的 Java 版相同，换后端不用改；控制台在 Java 版的基础上补回了原版 CAT 的主要功能。已部署的 Python 服务仍按原协议上报。

## 这一版做什么

- 客户端经 TCP `2280` 上报，服务端解码 `NT1` 和 `PT1`。`PT1` 是 Python 文本编码器使用的格式。
- HTTP `8080` 提供控制台、查询接口和客户端路由，兼容 Python 客户端的非标准请求。
- 按小时聚合 Transaction、Event、Problem、Heartbeat 和业务指标，写入 MySQL。客户端预先合并的数据按实际次数统计。
- Transaction、Event、Problem 另外按机器保存（每应用每小时最多 20 台），并记录分钟级曲线。
- 从调用埋点汇总 Cross、Dependency、Matrix、Storage 报表，生成全站拓扑和异常大盘。
- 天、周、月历史报表由小时报表合并，存入 MySQL 的 `history_report` 表。
- 业务指标是客户端 `logMetricForCount`、`logMetricForDuration` 等上报的数据，也可以用 `POST /api/metrics` 上报，在控制台 Business 页查看。
- 内置告警按分钟检查规则，通过 webhook 通知。
- 多个节点可以共享一个 MySQL 组成集群，默认单机。
- Logview 压缩后存本地磁盘，可按 `messageId` 回看并拼出跨进程调用链，默认保留 24 小时。
- 报表每 30 秒落库一次，只写有变化的小时。重启后先合并数据库里已有的数据，不会覆盖。

不包含原版 CAT 的 Alteration、HDFS（报表存在 MySQL，Logview 存在本地磁盘）、Prometheus exporter 和 `integration/` 下的第三方集成示例。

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
- **同一个库默认只能有一个服务端写入**。多个进程要给每个进程设置不同的 `CAT_NODE_ID`，否则会互相覆盖报表。Java 版和 Rust 版不能同时连一个库。
- **Python 客户端启动时，服务端必须可用**。连不上时它会停用采集，直到那个 Python 进程重启。
- **数据库账号需要 `ALTER` 权限**。启动时会把旧库的应用名列改成区分大小写，表很大时会锁表一段时间。
- **接口默认没有登录**，全部放行，请只在内网开放。设置 `CAT_ADMIN_PASSWORD` 后，修改配置、重建报表和查看告警规则需要登录，查询报表和 `POST /api/metrics` 仍然开放。告警通道会让服务端向填写的地址发 POST，建议开启登录，或用 `CAT_DENIED_PERMISSIONS` 禁用。

## 功能说明

### 控制台

侧栏是 Dashboard、Transaction、Event、Problem、Heartbeat、Cross、Business、State，顶部是 Logview、告警和配置。

| 菜单 | 包含的页面 |
| --- | --- |
| Dashboard | 异常大盘、全站拓扑、Storage 大盘、统计排行（服务端 / 客户端可用率、重请求、资源利用率、Jar 包、告警统计） |
| Transaction | Transaction、Matrix、Cache |
| Cross | Cross、Dependency |
| State | 自监控 State、集群、报表容量 |
| Logview | Logview、调用链 |
| 告警 | 告警记录、告警规则 |

分钟曲线可以对比昨天、上周或基线（前 7 天同一分钟的平均）。

### 历史报表

在报表页上切换天、周、月，接口加 `reportType=day|week|month`，`period` 填周期内任意时刻。周从周一开始，Heartbeat 只保留每台机器最后一次心跳。后台每 30 分钟把最近已定稿（超出 `CAT_LATE_HOURS`）的周期合并进 `history_report`，没有存档的周期在查询时合并。配置页或 `POST /api/history/rebuild` 可以重建。历史报表和告警记录保留 `CAT_REPORT_KEEP_DAYS` 的 4 倍，且不少于 400 天。

### 调用关系埋点

沿用原版 CAT 的约定：

- 远程调用的事务类型是 `Call`、`PigeonCall`、`OctoCall`，服务端是 `Service`、`PigeonService`、`OctoService`。
- 对端应用取子事件 `<类型>.app`，其次取 `Cat.logRemoteCallClient` 生成的 `RemoteCall` 子消息所属应用，最后取 `应用:方法` 形式名称里的前缀。对端机器取子事件 `<类型>.server` 或 `<类型>.client`。
- 服务端的根事务没有 `<类型>.app` 时，从父消息 ID 取调用方。
- `SQL` 事务用子事件 `SQL.Database`（JDBC URL 或库名）和 `SQL.Method` 标明库和操作。
- 缓存事务类型是 `Cache`、`Cache.<集群>`、`Squirrel.<集群>`；命中率来自同名事件，名称为 `<键>:Hit` / `<键>:Missed`。
- 跨进程调用链依赖 `Cat.logRemoteCallClient` 和 `Cat.logRemoteCallServer`。

### 主要接口

| 接口 | 说明 |
| --- | --- |
| `GET /api/reports/{transaction,event,problem,heartbeat,business,cross,dependency,matrix,storage}` | 支持 `reportType`；前三种支持 `ip`（或 `ip=group:分组`）和 `grouped=true` |
| `GET /api/trend` | 曲线，参数 `report`、`type`、`name`、`compare` |
| `GET /api/top`、`/api/topology`、`/api/dependency`、`/api/storage`、`/api/cache`、`/api/statistics`、`/api/overload` | 各类分析报表 |
| `GET /api/logview`、`/api/trace` | 单条消息树和跨进程调用链 |
| `GET /api/state` | 节点状态和接入量 |
| `GET /api/alerts`，`GET`/`PUT /api/alerts/config`，`POST /api/alerts/test` | 告警 |
| `GET`/`PUT /api/ops` | 项目、按应用采样和路由、过滤、机器分组、拓扑阈值 |
| `POST /api/history/rebuild`、`POST /api/metrics` | 重建历史报表、HTTP 上报指标 |

HTTP 上报指标示例，`type` 可选 `count`、`duration`、`latest`，`timestamp` 为可选的毫秒时间：

```json
{"domain": "order", "metrics": [{"key": "created", "count": 3, "tags": "city=sh"}, {"key": "cost", "type": "duration", "count": 2, "sum": 80}]}
```

### 告警

在「告警 → 告警规则」配置。来源支持 Transaction、Event、Problem、Business、Heartbeat、Dependency；条件支持窗口内每分钟高于 / 低于阈值、合计高于 / 低于阈值、相对基线涨跌和相邻分钟涨跌（阈值为百分比）。Problem 按 Status 匹配，如 `Exception`、`failure`、`long`。Heartbeat 的名称是指标名，仓库里的 Java 客户端如 `system.load.average`，其他扩展为 `分组.指标`。

通知通道是 HTTP POST，格式有 JSON、企业微信、钉钉、飞书和自定义模板。原版 CAT 的邮件、短信、微信通知也是调用 HTTP 网关，可以用自定义模板对接。模板变量为 `${title}`、`${content}`、`${receiver}`、`${domain}`、`${type}`，以 `{` 或 `[` 开头时按 JSON 发送，否则按表单发送。

### 集群

各节点连接同一个库，使用相同的 `CAT_TIMEZONE`，并分别设置：

```bash
CAT_NODE_ID=cat-1 CAT_ADVERTISE_IP=10.0.0.5 CAT_NODE_URL=http://10.0.0.5:8080 ./cat-server
```

- 节点每 5 秒在 `cluster_node` 表登记，20 秒没有心跳视为离线。标识最小的存活节点负责告警和历史合并。
- `/cat/s/router` 下发存活节点，可在配置页为应用指定优先节点。
- 每个节点的小时报表分开存储（节点标识写在 `hourly_report.ip`），查询时合并。其他节点的数据在落库后才可见。
- 本节点没有的 Logview 会向其他节点索取，所以节点之间要能访问对方的 HTTP 端口。
- 集群模式下忽略配置页保存的对外 IP，各节点使用自己的 `CAT_ADVERTISE_IP`。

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
| `CAT_NODE_ID` | 空 | 集群节点标识，设置后进入集群模式 | 无 |
| `CAT_NODE_URL` | `http://<对外 IP>:<HTTP 端口>` | 其他节点访问本节点的地址 | 无 |
| `CAT_ALERT_INTERVAL_MS` | `60000` | 告警检查间隔，毫秒 | 无 |
| `CAT_ADMIN_USER` | `admin` | 管理员用户名 | 无 |
| `CAT_ADMIN_PASSWORD` | 空 | 管理员密码，至少 8 个字符；为空时不启用登录 | 无 |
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
- `cat-rs/crates/server`：收包、小时与历史报表、告警、集群、Logview、路由和查询接口
- `cat-rs/crates/tools`：压测、镜像、重放、对比工具
- `cat-ui`：Vue + TypeScript 控制台
- [`lib/`](lib/README.zh-CN.md)：Java、C、C++、Python、Go、Node.js、C#、Erlang 客户端，构建方法见各自目录
- `script/CatApplication.sql`：MySQL 表结构

Java 客户端不在 Cargo 工作区里，要进目录单独构建，生成 `target/cat-client-3.1.0.jar`：

```bash
cd lib/java && mvn -B -DskipTests -Dmaven.javadoc.skip=true package
```

## License

Apache 2.0
