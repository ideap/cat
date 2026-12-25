"""用真实的 Python 客户端发送固定的数据。参数：应用名、编码器（0 是 PT1，1 是 NT1）、demo 或 sample。"""
import os
import sys
import time

sys.path.insert(0, os.environ["CAT_REPO"] + "/lib/python/src")
import cat
from cat.heartbeat import _build_heartbeat

domain, encoder, mode = sys.argv[1], int(sys.argv[2]), sys.argv[3]
cat.init(domain, encoder=encoder)
time.sleep(1.5)
if mode == "demo":
    with cat.Transaction("Trans", "T1") as t:
        cat.log_event("Event", "E1")
        cat.log_event("Event", "E2", "failed", "中文 debug=1")
        t.add_data("ctx")
        t.add_data("foo", "bar")
        time.sleep(0.012)
    t = cat.Transaction("Trans", "Atomic")
    t.set_duration(500)
    t.set_status("error")
    t.complete()
    try:
        1 / 0
    except Exception as e:
        cat.log_exception(e)
    cat.log_event("Tabbed", "tab", "0", "a\tb\nc")
    for _ in range(5):
        cat.metric("m.count").count(2)
    cat.metric("m.dur").duration(152)
    _build_heartbeat()
else:  # sample：先把服务端采样率设为 0.1
    for i in range(1000):
        with cat.Transaction("S", "t") as t:
            cat.log_event("SE", "e", "0" if i % 10 else "bad")
            if i % 100 == 0:
                t.set_status("ERR")
time.sleep(4)
sys.stdout.flush()
os._exit(0)  # 客户端没有可靠的退出接口
