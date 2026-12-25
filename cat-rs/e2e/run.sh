#!/usr/bin/env bash
# 用真实的 Java、Python 客户端验证服务端。需要 MySQL、JDK、Maven、Python 3，并占用 2280 和 8080 端口。
# 会删除并重建数据库 CAT_E2E_DATABASE_URL，默认 mysql://root:root@127.0.0.1:3306/cat_e2e。
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
database_url=${CAT_E2E_DATABASE_URL:-mysql://root:root@127.0.0.1:3306/cat_e2e}
client_xml=/data/appdatas/cat/client.xml
server=
export CAT_REPO=$root PYTHONDONTWRITEBYTECODE=1

[[ $database_url =~ ^mysql://([^:]+):([^@]*)@([^:/]+):([0-9]+)/([A-Za-z0-9_]+)$ ]] || { echo "CAT_E2E_DATABASE_URL 格式应为 mysql://用户:密码@主机:端口/库名" >&2; exit 1; }
database=${BASH_REMATCH[5]}
mysql_args=(-h "${BASH_REMATCH[3]}" -P "${BASH_REMATCH[4]}" -u "${BASH_REMATCH[1]}" --batch --skip-column-names)
export MYSQL_PWD=${BASH_REMATCH[2]}
[[ $database == *e2e* ]] || { echo "库名必须含 e2e，因为会被删除重建" >&2; exit 1; }

cleanup() {
  status=$?
  if [[ -n $server ]]; then kill "$server" 2>/dev/null || true; wait "$server" 2>/dev/null || true; fi
  if [[ -e $work/client.xml.bak ]]; then cp -p "$work/client.xml.bak" "$client_xml"; elif [[ -e $work/client.xml.new ]]; then rm -f "$client_xml"; fi
  mysql "${mysql_args[@]}" -e "DROP DATABASE IF EXISTS \`$database\`" || true
  if [[ $status -ne 0 ]]; then echo "--- 服务端日志" >&2; tail -n 50 "$work/server.log" >&2 || true; fi
  rm -rf "$work"
  exit "$status"
}
trap cleanup EXIT

for port in 2280 8080; do
  if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then echo "端口 $port 已被占用" >&2; exit 1; fi
done

echo "== 准备"
(cd "$root/cat-rs" && cargo build --release --locked -p cat-server)
python3 -m venv "$work/venv"
"$work/venv/bin/pip" install -q 'cffi>=1.11,<2.0'
cp -r "$root/lib/java" "$work/java"
(cd "$work/java" && mvn -q -B -DskipTests -Dmaven.javadoc.skip=true package)

# Python 客户端只认这个路径。
sudo=$([[ $(id -u) -eq 0 ]] || echo sudo)
[[ -w $(dirname "$client_xml") ]] || $sudo install -d -o "$(id -un)" "$(dirname "$client_xml")"
if [[ -e $client_xml ]]; then cp -p "$client_xml" "$work/client.xml.bak"; fi
cat >"$work/client.xml.new" <<'XML'
<?xml version="1.0" encoding="utf-8"?>
<config mode="client">
    <servers>
        <server ip="127.0.0.1" port="2280" http-port="8080"/>
    </servers>
</config>
XML
cp "$work/client.xml.new" "$client_xml"

mysql "${mysql_args[@]}" -e "DROP DATABASE IF EXISTS \`$database\`; CREATE DATABASE \`$database\`"
CAT_DATABASE_URL=$database_url CAT_LOGVIEW_DIR=$work/logview CAT_TCP_PORT=2280 CAT_HTTP_PORT=8080 CAT_ADVERTISE_IP=127.0.0.1 CAT_TIMEZONE=Asia/Shanghai \
  "$root/cat-rs/target/release/cat-server" >"$work/server.log" 2>&1 &
server=$!
base=http://127.0.0.1:8080
for _ in $(seq 50); do
  curl -fs "$base/health/ready" >/dev/null && break
  kill -0 "$server" || { echo "服务端启动失败" >&2; exit 1; }
  sleep 0.2
done
curl -fsS "$base/health/ready" >/dev/null

python=$work/venv/bin/python
check() { "$python" "$root/cat-rs/e2e/check.py" "$base" "$work/server.log" "$1"; }
client() { TZ=$1 "$python" "$root/cat-rs/e2e/client.py" "e2e-$2" "$3" "$4"; }
sample() { curl -fsS -X PUT -H 'Content-Type: application/json' -d "{\"sample\":$1}" "$base/api/config" >/dev/null; }

echo "== Python 客户端"
client Asia/Shanghai py-nt1 1 demo
check py-nt1
client Asia/Shanghai py-pt1 0 demo
check py-pt1
client UTC py-pt1-utc 0 demo
check py-pt1-utc
sample 0.1
client Asia/Shanghai py-sample 1 sample
check py-sample
sample 1

echo "== Java 客户端"
# 单独的 CAT_HOME，这样不读也不改本机的 client_cache.xml。客户端直接拼接文件名，所以结尾的斜杠不能省。
mkdir "$work/cat-home"
CAT_HOME=$work/cat-home/ java -cp "$work/java/target/cat-client-3.1.0.jar" "$root/cat-rs/e2e/JavaDemo.java" e2e-java
check java

echo "== 停机"
kill -TERM "$server"
wait "$server" || { echo "停机退出码 $?" >&2; exit 1; }
server=
saved=$(mysql "${mysql_args[@]}" "$database" -e "SELECT COUNT(DISTINCT domain) FROM hourly_report WHERE domain LIKE 'e2e-%' AND name = 'transaction'")
[[ $saved == 5 ]] || { echo "停机后数据库里有 $saved 个应用，应为 5" >&2; exit 1; }
echo "E2E OK"
