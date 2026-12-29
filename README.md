# CAT

CAT 是实时应用监控平台。**这个分支（`rust`）是 Rust 版后端，Java 版在 [`master`](https://github.com/ideap/cat/tree/master) 分支。** Rust 版还没有切换上线，目前线上用的仍是 `master` 的 Java 版。

本分支包含 Rust 服务端 `cat-rs`、Vue + TypeScript 控制台 `cat-ui`、`lib/` 下的多语言客户端、`integration/` 集成示例和 `helm/` 部署 chart。Java 客户端与 `master` 上的 Java 版相同，换后端不用改；服务端和控制台补回了原版 CAT 的报表、告警、配置和集群能力。已部署的 Python 服务仍按原协议上报。

## 这一版做什么

- 客户端经 TCP `2280` 上报，服务端解码 `NT1` 和 `PT1`。`PT1` 是 Python 文本编码器使用的格式。
- HTTP `8080` 提供控制台、查询接口和客户端路由，兼容 Python 客户端的非标准请求。
- 按小时聚合 Transaction、Event、Problem、Heartbeat 和业务指标，写入 MySQL。客户端预先合并的数据按实际次数统计。
- Transaction、Event、Problem 另外按机器保存（每应用每小时默认最多 2000 台），分钟曲线也按机器记录。Transaction 提供耗时分布和多档分位数。
- 从调用埋点汇总 Cross、Dependency、Matrix、Storage 报表，生成全站拓扑和异常大盘。
- 天、周、月历史报表由小时报表合并，存入 MySQL 的 `history_report` 表，也可以查询自定义时间范围。
- 业务指标是客户端 `logMetricForCount`、`logMetricForDuration` 等上报的数据，也可以用 `POST /api/metrics` 上报，在控制台 Business 页查看。
- 内置告警按分钟检查规则，通过 webhook 或 SMTP 邮件通知，支持按接收人和项目分发。
- 可选登录，支持多用户、角色权限和 LDAP。
- 多个节点可以共享一个 MySQL 组成集群，实时合并各节点的报表，并可分配节点角色。默认单机。
- Logview 压缩后存本地磁盘，可按 `messageId` 回看并拼出跨进程调用链，默认保留 24 小时。
- 报表每 30 秒落库一次，只写有变化的小时。重启后先合并数据库里已有的数据，不会覆盖。

不包含原版 CAT 的 Alteration、HDFS（报表存在 MySQL，Logview 存在本地磁盘）、NM1 协议、仅对接点评等公司内部系统的 SSO / CMDB / Chrome 插件，以及旧版 `/cat/r/*` 页面和接口格式。客户端依赖的 `/cat/s/router` 和 `/cat/s/launch` 保留。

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

控制台在 `http://127.0.0.1:8080/`。用容器运行见 [docker/README.md](docker/README.md)，部署到 Kubernetes 见 [helm/README.md](helm/README.md)。

### 部署前必读

- **`CAT_ADVERTISE_IP` 必须设成客户端能访问的 IPv4 地址**，不能填域名。服务端会把它下发给客户端，默认的 `127.0.0.1` 只适合本机试用。
- **同一个库默认只能有一个服务端写入**。多个进程要给每个进程设置不同的 `CAT_NODE_ID`，否则会互相覆盖报表。Java 版和 Rust 版不能同时连一个库。
- **Python 客户端启动时，服务端必须可用**。连不上时它会停用采集，直到那个 Python 进程重启。
- **数据库账号需要 `ALTER` 权限**。启动时会把旧库的应用名列改成区分大小写，表很大时会锁表一段时间。
- **接口默认没有登录**，全部放行，请只在内网开放。设置 `CAT_ADMIN_PASSWORD` 后启用登录和角色权限，默认情况下查询报表和 `POST /api/metrics` 仍然开放。告警通道会让服务端向填写的地址发请求，建议开启登录，或用 `CAT_DENIED_PERMISSIONS` 禁用。

## 功能说明

### 控制台

侧栏是 Dashboard、Transaction、Event、Problem、Heartbeat、Cross、Business、State，顶部是 Logview、告警和配置。

| 菜单 | 包含的页面 |
| --- | --- |
| Dashboard | 异常大盘、全站拓扑、Storage 大盘、统计排行（服务端 / 客户端可用率、重请求、资源利用率、Jar 包、告警统计、全站汇总） |
| Transaction | Transaction、Matrix、Cache |
| Cross | Cross、Dependency |
| State | 自监控 State 及其历史、集群与节点运维、报表容量 |
| Logview | Logview、调用链 |
| 告警 | 告警记录与同期问题摘要、告警规则 |
| 配置 | 基础配置、报表与路由策略、用户与权限 |

分钟曲线可以对比昨天、上周或基线。基线默认是前 7 天同一分钟的平均，天数和权重可在「报表与路由策略」修改。

- **Transaction / Event**：可按机器或机器分组查看，曲线随之切换。点击名称查看按机器分布、失败与最慢样本、失败状态码；Transaction 另有耗时分布、标准差和 50 到 99.99 线。配置了需要分钟级分位数的类型后，还会显示每分钟的 95 / 99 线。
- **Problem**：按原版口径分为 `error`、各事务类型的失败、分级慢调用（`long-url`、`long-sql`、`long-service`、`long-call`、`long-cache`）和 `heartbeat`，可按机器、线程组和分钟下钻，也能切回「简表视图」。
- **Dashboard**：异常大盘展示慢调用和异常最多的机器，可查看单个应用最近 60 分钟的健康度；拓扑支持按项目分组的大盘；Storage 支持分组、慢调用数和告警数。
- **Business**：配置了标题、单位或表达式的指标优先展示，看板可以汇集多个应用的指标。Heartbeat 可配置标题、单位、换算、增量和隐藏。

### 历史报表

在报表页上切换天、周、月，接口加 `reportType=day|week|month`，`period` 填周期内任意时刻。周从周一开始，Heartbeat 历史显示各时段的平均值。自定义范围用 `reportType=custom&period=<起点>&end=<终点>`，终点不含在内，最长 92 天，查询时合并。线程分组明细只在小时报表里保留。后台每 30 分钟把最近已定稿（超出 `CAT_LATE_HOURS`）的周期合并进 `history_report`，没有存档的周期在查询时合并。配置页或 `POST /api/history/rebuild` 可以重建。历史报表和告警记录保留 `CAT_REPORT_KEEP_DAYS` 的 4 倍，且不少于 400 天。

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
| `GET /api/trend` | 曲线，参数 `report`、`type`、`name`、`ip`、`compare` |
| `GET /api/detail`、`/api/problems`、`/api/business` | 统计明细、分类问题、已配置的业务指标和看板 |
| `GET /api/top`、`/api/health`、`/api/topology`、`/api/dependency`、`/api/storage`、`/api/cache`、`/api/statistics`、`/api/overload` | 各类分析报表 |
| `GET /api/logview`、`/api/trace` | 单条消息树和跨进程调用链 |
| `GET /api/state`、`/api/state/history` | 节点实时状态、State 报表 |
| `GET /api/system`、`POST /api/system/checkpoint` | 进程与线程状况、立即落库 |
| `GET`/`POST /api/alerts`，`GET /api/alerts/summary`，`POST /api/alerts/send` | 告警记录、外部写入、摘要和通过已有通道发送 |
| `GET`/`PUT /api/alerts/config`，`POST /api/alerts/test` | 告警配置 |
| `GET`/`PUT /api/ops` | 项目、采样、路由、过滤、容量、慢调用阈值、展示策略、业务指标和拓扑规则 |
| `GET`/`PUT /api/access`，`POST /api/login`、`/api/logout`，`GET /api/session` | 用户权限与登录 |
| `POST /api/history/rebuild`、`POST /api/metrics` | 重建历史报表、HTTP 上报指标 |

HTTP 上报指标示例，`type` 可选 `count`、`duration`、`latest`，`timestamp` 为可选的毫秒时间：

```json
{"domain": "order", "metrics": [{"key": "created", "count": 3, "tags": "city=sh"}, {"key": "cost", "type": "duration", "count": 2, "sum": 80}]}
```

### 告警

在「告警 → 告警规则」配置。

- **来源**：Transaction、Event、Problem、Business、Heartbeat、Dependency、Storage 和服务端自身监控。Problem 按异常类型或 `long-sql` 等匹配。Heartbeat 的名称是指标名，仓库里的 Java 客户端如 `system.load.average`，其他扩展为 `分组.指标`。Storage 的目标写作 `存储;机器;操作`。自身监控的目标是 `node`（接入量与丢失）、`delay`、`dumpLoss`、`offline`。
- **条件**：窗口内每分钟高于 / 低于阈值、合计高于 / 低于阈值、相对基线涨跌（百分比或绝对值）、相邻分钟涨跌，以及用 `last`、`first`、`avg`、`sum`、`max`、`min`、`base`、`n` 写的表达式，如 `last > base * 2`。
- **规则**：可设每日生效时段、需同时满足的附加条件、其他级别的备选条件、组内优先级、静默时间和恢复通知。
- **异常**：按应用配置每分钟异常数阈值（`default` 兜底，`Total` 表示全部），排除名单里的异常不参与。
- **分发**：接收人按来源和项目配置，默认接收人与项目接收人合并。分发策略按来源、项目和级别选择通道。没有指定通道也没有匹配策略时发给全部启用的通道。「全局暂停发送」期间只记录不通知。
- **通道**：SMTP 邮件（服务器用 `CAT_SMTP_*` 配置），以及 HTTP GET / POST，格式有 JSON、企业微信、钉钉、飞书和自定义模板。短信、微信可像原版一样用自定义模板对接 HTTP 网关。模板变量为 `${title}`、`${content}`、`${receiver}`、`${domain}`、`${type}`、`${time}`，以 `{` 或 `[` 开头时按 JSON 发送，否则按表单发送。

### 用户与权限

设置 `CAT_ADMIN_PASSWORD` 后，这个内置管理员的级别是 100，可以在「配置 → 用户与权限」添加用户。沿用原版的数值角色：用户级别不低于接口要求的级别就能访问。默认角色是 viewer（1）、operator（10）、admin（50）。告警相关的修改默认需要 10 级，系统配置和用户管理需要 50 级，其余接口公开，可按权限码覆盖，如把 `report:*` 设为 1。

配置 `CAT_LDAP_URL` 后可以用 LDAP 登录。没有在本系统登记的 LDAP 用户使用 `CAT_LDAP_ROLE`。集群各节点要设置相同的管理员密码。

### 集群

各节点连接同一个库，使用相同的 `CAT_TIMEZONE`，并分别设置：

```bash
CAT_NODE_ID=cat-1 CAT_ADVERTISE_IP=10.0.0.5 CAT_NODE_URL=http://10.0.0.5:8080 ./cat-server
```

- 节点每 5 秒在 `cluster_node` 表登记，20 秒没有心跳视为离线。
- `CAT_ROLES` 指定节点角色：`consumer` 接收数据，`job` 合并历史报表，`alarm` 检查告警，`send` 发送通知，单独写 `console` 只提供查询。`job` 和 `alarm` 各由具备该角色且标识最小的存活节点执行。没有 `send` 角色的节点把通知转给有该角色的节点。
- `/cat/s/router` 下发存活的消费节点。可以为应用指定优先节点，也可以配置节点权重、启停、服务器组、按网段匹配的策略和备用地址。
- 每个节点的小时报表分开存储（节点标识写在 `hourly_report.ip`）。查询时向其他节点拉取尚未落库的实时数据一并合并，节点不可达时用已落库的数据。
- 本节点没有的 Logview 会向其他节点索取，所以节点之间要能访问对方的 HTTP 端口。启用登录后节点间接口需要凭据。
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
| `CAT_LONG_TRANSACTION_MS` | `1000` | 长事务阈值，毫秒 | `cat.long-transaction-ms`；只影响简表等沿用 `long` 口径的统计，分级慢调用另有阈值 |
| `CAT_FLUSH_INTERVAL_MS` | `30000` | 报表落库间隔，进程崩溃时最多丢这么久的报表 | `cat.flush-interval-ms`，默认 5000 |
| `CAT_REPORT_KEEP_DAYS` | `90` | 小时报表保留天数，`0` 表示不清理 | 无，不清理 |
| `CAT_LATE_HOURS` | `24` | 接受多少小时以内的迟到消息 | 无，不限制 |
| `CAT_TIMEZONE` | `Asia/Shanghai` | 小时报表的时区，只支持与 UTC 相差整小时的时区 | JVM 时区 |
| `CAT_WEB_DIR` | `./web` | 控制台构建产物目录 | 无，打包在 jar 里 |
| `CAT_DENIED_PERMISSIONS` | 空 | 禁用的权限码，逗号分隔 | 无 |
| `CAT_NODE_ID` | 空 | 集群节点标识，设置后进入集群模式 | 无 |
| `CAT_NODE_URL` | `http://<对外 IP>:<HTTP 端口>` | 其他节点访问本节点的地址 | 无 |
| `CAT_ROLES` | `consumer,job,alarm,send` | 节点角色，见「集群」 | `job-machine`、`alarm-machine`、`send-machine` |
| `CAT_ALERT_INTERVAL_MS` | `60000` | 告警检查间隔，毫秒 | 无 |
| `CAT_ADMIN_USER` | `admin` | 管理员用户名 | 无 |
| `CAT_ADMIN_PASSWORD` | 空 | 管理员密码，至少 8 个字符；为空时不启用登录 | 无 |
| `CAT_LDAP_URL` | 空 | LDAP 地址，如 `ldaps://ldap.example.com`，需同时启用登录 | 无 |
| `CAT_LDAP_USER_DN_TPL` | 空 | 用户 DN 模板，如 `uid={0},ou=people,dc=example,dc=com` | 无 |
| `CAT_LDAP_ROLE` | `1` | 未登记的 LDAP 用户的角色级别 | 无 |
| `CAT_SMTP_HOST` | 空 | SMTP 服务器，为空时不能发邮件 | 原版经 HTTP 网关发送 |
| `CAT_SMTP_TLS` | `starttls` | `starttls`、`tls` 或 `none` | 无 |
| `CAT_SMTP_PORT` | `587` / `465` / `25` | 默认随加密方式 | 无 |
| `CAT_SMTP_FROM` | 空 | 发件人，配置 SMTP 时必填 | 无 |
| `CAT_SMTP_USER`、`CAT_SMTP_PASSWORD` | 空 | SMTP 登录信息，可留空 | 无 |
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
- 每个应用每小时默认最多 100 个类型、每个类型 500 个名称、1000 个问题、2000 台机器和 1000 项业务指标，超出的类型和名称归入 `OTHERS`。这些上限以及调用关系（20000）、分钟曲线（100000）、跨应用扫描（5000）和调用链 span（5000）都可以在「报表与路由策略」调整，其中前七项还能按应用覆盖。调高上限会增加内存和存储占用。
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
- `integration/`：原样保留的社区集成示例，基于原版 Java 客户端的埋点方式在 Rust 版同样适用；其中提到旧页面地址或旧表结构的部分（如 `cat-alert`）不适用于 Rust 版
- [`helm/`](helm/README.md)：Rust 版的 Kubernetes Helm chart
- [`lib/`](lib/README.zh-CN.md)：Java、C、C++、Python、Go、Node.js、C#、Erlang 客户端，构建方法见各自目录
- `script/CatApplication.sql`：MySQL 表结构

Java 客户端不在 Cargo 工作区里，要进目录单独构建，生成 `target/cat-client-3.1.0.jar`：

```bash
cd lib/java && mvn -B -DskipTests -Dmaven.javadoc.skip=true package
```

## License

Apache 2.0
