"""按 NT1/PT1 协议发送固定的演示或采样数据。参数：应用名、编码器（0 是 PT1，1 是 NT1）、demo 或 sample。"""
import os
import socket
import struct
import sys
import time
from datetime import datetime
from zoneinfo import ZoneInfo

DOMAIN, ENCODER, MODE = sys.argv[1], int(sys.argv[2]), sys.argv[3]
HOST, IP, GROUP, TID, TNAME = socket.gethostname(), "127.0.0.1", "main", str(os.getpid()), "main"
IP_HEX = "7f000001"
ZONE = ZoneInfo(os.environ.get("TZ", "Asia/Shanghai"))
SEQ = 0


def now_ms():
    return int(time.time() * 1000)


def message_id():
    global SEQ
    SEQ += 1
    return f"{DOMAIN}-{IP_HEX}.{os.getpid()}-{now_ms() // 3_600_000}-{SEQ}"


def varint(value):
    out = bytearray()
    while value >= 0x80:
        out.append(value & 0x7F | 0x80)
        value >>= 7
    out.append(value)
    return bytes(out)


def nstr(text):
    raw = text.encode()
    return varint(len(raw)) + raw


def pt1_time(ms):
    local = datetime.fromtimestamp(ms / 1000, ZONE)
    return local.strftime("%Y-%m-%d %H:%M:%S.") + f"{local.microsecond // 1000:03d}"


def frame(payload):
    return struct.pack(">I", len(payload)) + payload


class Nt1:
    def __init__(self, mid):
        self.buf = bytearray(b"NT1")
        for field in (DOMAIN, HOST, IP, GROUP, TID, TNAME, mid, "", "", ""):
            self.buf += nstr(field)

    def start(self, mtype, name, ts):
        self.buf += b"t" + varint(ts) + nstr(mtype) + nstr(name)

    def end(self, status, data, duration_us):
        self.buf += b"T" + nstr(status) + nstr(data) + varint(duration_us)

    def event(self, mtype, name, status, data, ts):
        self.buf += b"E" + varint(ts) + nstr(mtype) + nstr(name) + nstr(status) + nstr(data)

    def metric(self, name, status, data, ts):
        self.buf += b"M" + varint(ts) + nstr("") + nstr(name) + nstr(status) + nstr(data)

    def heartbeat(self, name, data, ts):
        self.buf += b"H" + varint(ts) + nstr("Heartbeat") + nstr(name) + nstr("0") + nstr(data)

    def payload(self):
        return bytes(self.buf)


class Pt1:
    def __init__(self, mid):
        self.lines = [f"PT1\t{DOMAIN}\t{HOST}\t{IP}\t{GROUP}\t{TID}\t{TNAME}\t{mid}\tnull\tnull\tnull\n"]

    def start(self, mtype, name, ts):
        self.lines.append(f"t{pt1_time(ts)}\t{mtype}\t{name}\t\n")

    def end(self, status, data, duration_us, mtype, name, ts):
        self.lines.append(f"T{pt1_time(ts)}\t{mtype}\t{name}\t{status}\t{duration_us}us\t{data}\t\n")

    def atomic(self, mtype, name, status, data, duration_us, ts):
        self.lines.append(f"A{pt1_time(ts)}\t{mtype}\t{name}\t{status}\t{duration_us}us\t{data or 'null'}\t\n")

    def event(self, mtype, name, status, data, ts):
        self.lines.append(f"E{pt1_time(ts)}\t{mtype}\t{name}\t{status}\t{data}\t\n")

    def metric(self, name, status, data, ts):
        self.lines.append(f"M{pt1_time(ts)}\t\t{name}\t{status}\t{data}\t\n")

    def heartbeat(self, name, data, ts):
        self.lines.append(f"H{pt1_time(ts)}\tHeartbeat\t{name}\t0\t{data}\t\n")

    def payload(self):
        return "".join(self.lines).encode()


def send(sock, payload):
    sock.sendall(frame(payload))


def demo(sock, binary):
    ts = now_ms()
    tree = Nt1(message_id()) if binary else Pt1(message_id())
    tree.start("Trans", "T1", ts)
    tree.event("Event", "E1", "0", "", ts)
    tree.event("Event", "E2", "failed", "中文 debug=1", ts)
    if binary:
        tree.end("0", "ctx&foo=bar", 12_000)
    else:
        tree.end("0", "ctx&foo=bar", 12_000, "Trans", "T1", ts)
    send(sock, tree.payload())

    ts = now_ms()
    atomic = Nt1(message_id()) if binary else Pt1(message_id())
    if binary:
        atomic.start("Trans", "Atomic", ts)
        atomic.end("error", "", 500_000)
    else:
        atomic.atomic("Trans", "Atomic", "error", "", 500_000, ts)
    send(sock, atomic.payload())

    ts = now_ms()
    err = Nt1(message_id()) if binary else Pt1(message_id())
    err.event("Exception", "ZeroDivisionError", "ERROR", "division by zero", ts)
    send(sock, err.payload())

    ts = now_ms()
    tab = Nt1(message_id()) if binary else Pt1(message_id())
    tab.event("Tabbed", "tab", "0", "a\tb\nc", ts)
    send(sock, tab.payload())

    ts = now_ms()
    metric = Nt1(message_id()) if binary else Pt1(message_id())
    if binary:
        metric.start("System", "MetricAggregator", ts)
        metric.metric("m.count", "C", "10", ts)
        metric.metric("m.dur", "S,C", "1,152", ts)
        metric.end("0", "", 0)
    else:
        metric.metric("m.count", "C", "10", ts)
        metric.metric("m.dur", "S,C", "1,152", ts)
    send(sock, metric.payload())

    ts = now_ms()
    hb = Nt1(message_id()) if binary else Pt1(message_id())
    hb.heartbeat(IP, "<status>e2e</status>", ts)
    send(sock, hb.payload())


def sample(sock):
    for i in range(1000):
        ts = now_ms()
        tree = Nt1(message_id())
        status = "ERR" if i % 100 == 0 else "0"
        tree.start("S", "t", ts)
        tree.event("SE", "e", "0" if i % 10 else "bad", "", ts)
        tree.end(status, "", 1000)
        send(sock, tree.payload())


with socket.create_connection(("127.0.0.1", 2280), timeout=10) as sock:
    if MODE == "demo":
        demo(sock, ENCODER == 1)
    else:
        sample(sock)
    sock.shutdown(socket.SHUT_WR)
