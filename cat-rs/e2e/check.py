"""断言服务端收到的报表和 Logview。参数：服务端地址、服务端日志文件、场景名。"""
import json
import sys
import time
import urllib.parse
import urllib.request
from datetime import datetime, timedelta

BASE, SERVER_LOG, SCENARIO = sys.argv[1:4]
DEADLINE = time.time() + 45  # 客户端每秒聚合上报一次，所以轮询，不固定睡眠


def api(path, **query):
    with urllib.request.urlopen(f"{BASE}{path}?{urllib.parse.urlencode(query)}", timeout=10) as response:
        return json.load(response)


def data(path, **query):
    body = api(path, **query)
    assert body["code"] == 0, body
    return body["data"]


def periods():
    """最近两个小时，避免测试跨整点时漏数。"""
    now = datetime.fromisoformat(data("/api/overview")["period"])
    return [(now - timedelta(hours=n)).strftime("%Y-%m-%dT%H:%M") for n in (1, 0)]


def items(kind, domain):
    return [item for period in periods() for item in data(f"/api/reports/{kind}", domain=domain, period=period)["items"]]


def totals(kind, domain):
    """(type, name) -> (次数, 失败)"""
    result = {}
    for item in items(kind, domain):
        count, fail = result.get((item["type"], item["name"]), (0, 0))
        result[item["type"], item["name"]] = (count + item["count"], fail + item["failCount"])
    return result


def expect(actual, expected):
    wrong = {key: (actual.get(key), value) for key, value in expected.items() if actual.get(key) != value}
    assert not wrong, f"(实际, 期望): {wrong}"


def metrics(domain):
    """(名称, 标签) -> (kind, 次数, 总和)"""
    result = {}
    for item in items("business", domain):
        kind, count, total = result.get((item["name"], item["tags"]), (item["kind"], 0, 0))
        result[item["name"], item["tags"]] = (kind, count + item["count"], total + item["sum"])
    return result


def nodes(message):
    yield message
    for child in message["children"]:
        yield from nodes(child)


def logview_data(kind, domain, key):
    """按报表里的样本 messageId 打开 Logview，返回对应消息的 data。"""
    message_id = next(i["sampleMessageId"] for i in items(kind, domain) if (i["type"], i["name"]) == key)
    tree = data("/api/logview", messageId=message_id)
    return next(n["data"] for n in nodes(tree["message"]) if (n["type"], n["name"]) == key)


def check_nothing_lost():
    """不算长度非法的连接：有的开发环境会用 HTTP、TLS 探测新开的端口。客户端发错长度时，次数断言会失败。"""
    with open(SERVER_LOG, encoding="utf-8") as log:
        probes = sum("帧长度不合法" in line for line in log)
    lost = data("/api/overview")["lost"]
    assert lost <= probes, f"丢失 {lost} 帧，其中 {probes} 次是端口探测"


def check_common(domain):
    check_nothing_lost()
    heartbeats = items("heartbeat", domain)
    assert heartbeats and heartbeats[0]["data"], "没有心跳"
    ids = {i for problem in items("problem", domain) for i in problem["messageIds"]}
    assert ids, "Problem 没有 messageId"
    missing = [i for i in ids if api("/api/logview", messageId=i)["code"] != 0]
    assert not missing, f"Logview 找不到: {missing}"


def check_python(domain):
    check_common(domain)
    expect(totals("transaction", domain), {("Trans", "T1"): (1, 0), ("Trans", "Atomic"): (1, 1)})
    events = totals("event", domain)
    expect(events, {("Event", "E1"): (1, 0), ("Event", "E2"): (1, 1), ("Tabbed", "tab"): (1, 0)})
    assert "ZeroDivisionError" in {name for _, name in events}, events
    assert logview_data("event", domain, ("Event", "E2")) == "中文 debug=1"
    expect(metrics(domain), {("m.count", ""): ("count", 10, 0), ("m.dur", ""): ("duration", 1, 152)})


def check_text(domain):
    check_python(domain)
    assert logview_data("event", domain, ("Tabbed", "tab")) == "a\tb\nc"


def check_sample(domain):
    check_nothing_lost()
    expect(totals("transaction", domain), {("S", "t"): (1000, 10)})
    expect(totals("event", domain), {("SE", "e"): (1000, 100)})


def check_java(domain):
    check_common(domain)
    transactions = totals("transaction", domain)
    expect(transactions, {("URL", "/order/{num}/pay"): (1, 0), ("Call", "stock:deduct"): (1, 1), ("SQL", "root.q0"): (125, 5), ("SQL", "root.q1"): (125, 0), ("Task", "big"): (1, 0)})
    events = totals("event", domain)
    expect(events, {("Biz", "standalone"): (57, 3)})
    assert sum(count for (kind, _), (count, _) in events.items() if kind == "Loop") == 2500, events
    expect(metrics(domain), {("order.tag", "city=台北&ch=app"): ("count", 2, 0), ("order.time", ""): ("duration", 1, 25)})
    assert logview_data("event", domain, ("URL.Server", "10.0.0.9")) == "中文=订单&k=v\tTAB\nNL"


CHECKS = {"py-nt1": check_python, "py-pt1": check_text, "py-pt1-utc": check_text, "py-sample": check_sample, "java": check_java}
while True:
    try:
        CHECKS[SCENARIO](f"e2e-{SCENARIO}")
        print(f"{SCENARIO} 通过")
        break
    except (AssertionError, StopIteration, OSError) as e:
        if time.time() > DEADLINE:
            sys.exit(f"{SCENARIO} 失败: {type(e).__name__} {e}")
        time.sleep(1)
