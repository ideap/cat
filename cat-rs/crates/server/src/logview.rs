//! 目录 `{dir}/{epoch_hour}/`，小时取自 messageId。`data.blk` 是压缩块，`index.bin` 是 24 字节定长索引，整数都是小端。
//! 块：`LVB2` | comp_len u32 | raw_len u32 | crc32(comp) u32 | zstd(原始帧拼接)。
//! 索引：fnv1a64(messageId) u64 | 块在 data.blk 的偏移 u64 | 帧在解压后块内的偏移 u32 | 帧长 u32。
use std::{
    collections::HashMap,
    fmt::Write as _,
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use bytes::Bytes;
use cat_protocol::{Kind, Message, MessageId};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const MAGIC: &[u8; 4] = b"LVB2";
const ENTRY: usize = 24;
const SCAN_BYTES: usize = ENTRY * 16 * 1024;
const BLOCK_BYTES: usize = 256 * 1024;
const FLUSH_AFTER: Duration = Duration::from_millis(500);
const IDLE_CLOSE: Duration = Duration::from_secs(600);
const MAX_RAW: usize = 20 * 1024 * 1024;

pub fn fnv1a64(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

pub enum Command {
    Store { hour: i64, key: u64, frame: Bytes, permit: OwnedSemaphorePermit },
    Stop,
}

#[derive(Clone)]
pub struct LogviewQueue {
    tx: mpsc::Sender<Command>,
    budget: Arc<Semaphore>,
    dropped: Arc<AtomicU64>,
}

impl LogviewQueue {
    pub fn new(max_buffer_bytes: usize) -> (Self, mpsc::Receiver<Command>) {
        let (tx, rx) = mpsc::channel();
        (Self { tx, budget: Arc::new(Semaphore::new(max_buffer_bytes / 1024)), dropped: Arc::default() }, rx)
    }

    /// 不阻塞。缓冲超限、messageId 不合法或小时超出保留范围时丢弃 Logview 并计数，报表不受影响。
    pub fn offer(&self, message_id: &str, frame: Bytes, now_hour: i64, keep_hours: i64) -> bool {
        let hour = MessageId::parse(message_id).map(|id| id.hour).filter(|h| (now_hour - keep_hours..=now_hour + 1).contains(h));
        let permit = self.budget.clone().try_acquire_many_owned((frame.len() / 1024 + 1) as u32).ok();
        let sent = match (hour, permit) {
            (Some(hour), Some(permit)) => self.tx.send(Command::Store { hour, key: fnv1a64(message_id.as_bytes()), frame, permit }).is_ok(),
            _ => false,
        };
        if !sent {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
        sent
    }

    pub fn stop(&self) {
        let _ = self.tx.send(Command::Stop);
    }
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

struct HourFile {
    data: File,
    index: File,
    offset: u64,
    raw: Vec<u8>,
    entries: Vec<(u64, u32, u32)>,
    permits: Vec<OwnedSemaphorePermit>,
    first: Instant,
    last: Instant,
}

impl HourFile {
    fn open(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let append = |name: &str| OpenOptions::new().create(true).append(true).open(dir.join(name));
        let (data, index) = (append("data.blk")?, append("index.bin")?);
        trim_index(&index)?;
        let offset = data.metadata()?.len();
        let now = Instant::now();
        Ok(Self { data, index, offset, raw: Vec::with_capacity(BLOCK_BYTES + 64 * 1024), entries: Vec::new(), permits: Vec::new(), first: now, last: now })
    }

    fn push(&mut self, key: u64, frame: &[u8], permit: OwnedSemaphorePermit) {
        self.last = Instant::now();
        if self.entries.is_empty() {
            self.first = self.last;
        }
        self.entries.push((key, self.raw.len() as u32, frame.len() as u32));
        self.raw.extend_from_slice(frame);
        self.permits.push(permit);
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.entries.is_empty() {
            return Ok(());
        }
        let compressed = zstd::bulk::compress(&self.raw, 1)?;
        let mut block = Vec::with_capacity(compressed.len() + 16);
        block.extend_from_slice(MAGIC);
        for v in [compressed.len() as u32, self.raw.len() as u32, crc32fast::hash(&compressed)] {
            block.extend_from_slice(&v.to_le_bytes());
        }
        block.extend_from_slice(&compressed);
        let mut index = Vec::with_capacity(self.entries.len() * ENTRY);
        for (key, at, len) in &self.entries {
            index.extend_from_slice(&key.to_le_bytes());
            index.extend_from_slice(&self.offset.to_le_bytes());
            index.extend_from_slice(&at.to_le_bytes());
            index.extend_from_slice(&len.to_le_bytes());
        }
        let written = self.data.write_all(&block).and_then(|()| self.index.write_all(&index));
        self.raw.clear();
        self.entries.clear();
        self.permits.clear();
        self.offset = self.data.metadata()?.len();
        if written.is_err() {
            trim_index(&self.index)?;
        }
        written
    }
}

/// 去掉只写了一半的索引项（崩溃或磁盘写满），否则之后追加的项全部错位。
fn trim_index(index: &File) -> io::Result<()> {
    let len = index.metadata()?.len();
    index.set_len(len - len % ENTRY as u64)
}

/// 在独立线程里运行，收到 `Stop` 或发送端全部关闭后落盘并返回。
pub fn run_writer(rx: mpsc::Receiver<Command>, dir: PathBuf, now_hour: impl Fn() -> i64, keep_hours: impl Fn() -> i64) {
    let mut files: HashMap<i64, HourFile> = HashMap::new();
    let mut last_clean: Option<Instant> = None;
    let mut open_failures = 0u64;
    loop {
        let stop = match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Command::Store { hour, key, frame, permit }) => {
                let result = match files.entry(hour) {
                    std::collections::hash_map::Entry::Occupied(e) => Ok(e.into_mut()),
                    std::collections::hash_map::Entry::Vacant(e) => HourFile::open(&dir.join(hour.to_string())).map(|f| e.insert(f)),
                };
                match result {
                    Ok(f) => {
                        f.push(key, &frame, permit);
                        if f.raw.len() >= BLOCK_BYTES
                            && let Err(e) = f.flush()
                        {
                            tracing::warn!(hour, "logview write failed: {e}");
                        }
                    }
                    Err(e) => {
                        open_failures += 1;
                        if open_failures % 1000 == 1 {
                            tracing::warn!(hour, open_failures, "logview open failed: {e}");
                        }
                    }
                }
                false
            }
            Ok(Command::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => true,
            Err(mpsc::RecvTimeoutError::Timeout) => false,
        };
        for (hour, f) in &mut files {
            if (stop || f.first.elapsed() >= FLUSH_AFTER)
                && let Err(e) = f.flush()
            {
                tracing::warn!(hour, "logview write failed: {e}");
            }
        }
        if stop {
            return;
        }
        if last_clean.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
            last_clean = Some(Instant::now());
            files.retain(|_, f| f.last.elapsed() < IDLE_CLOSE);
            clean(&dir, &mut files, now_hour() - keep_hours());
        }
    }
}

fn clean(dir: &Path, files: &mut HashMap<i64, HourFile>, oldest: i64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Some(hour) = entry.file_name().to_str().and_then(|n| n.parse::<i64>().ok()) else { continue };
        if hour < oldest {
            files.remove(&hour);
            if let Err(e) = std::fs::remove_dir_all(entry.path()) {
                tracing::warn!(hour, "logview clean failed: {e}");
            }
        }
    }
}

/// 返回包含 4 字节长度前缀的原始帧。同一 messageId 有多条时返回最后写入的一条。阻塞 IO，调用方放进 `spawn_blocking`。
pub fn find(dir: &Path, message_id: &str) -> io::Result<Option<Vec<u8>>> {
    let Some(id) = MessageId::parse(message_id) else { return Ok(None) };
    let dir = dir.join(id.hour.to_string());
    let mut index = match File::open(dir.join("index.bin")) {
        Ok(v) => v,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut data = File::open(dir.join("data.blk"))?;
    let key = fnv1a64(message_id.as_bytes()).to_le_bytes();
    let u32_at = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes")) as usize;
    // 繁忙的小时索引有几百 MB，从尾部逐段读，内存占用固定。
    let mut buffer = vec![0; SCAN_BYTES];
    let len = index.metadata()?.len();
    let mut end = len - len % ENTRY as u64;
    while end > 0 {
        let start = end.saturating_sub(SCAN_BYTES as u64);
        let part = &mut buffer[..(end - start) as usize];
        index.seek(SeekFrom::Start(start))?;
        index.read_exact(part)?;
        end = start;
        for e in part.as_chunks::<ENTRY>().0.iter().rev().filter(|e| e[..8] == key) {
            data.seek(SeekFrom::Start(u64::from_le_bytes(e[8..16].try_into().expect("8 bytes"))))?;
            let mut head = [0u8; 16];
            data.read_exact(&mut head)?;
            let (compressed_len, raw_len) = (u32_at(&head, 4), u32_at(&head, 8));
            if &head[..4] != MAGIC || raw_len > MAX_RAW || compressed_len > MAX_RAW {
                return Err(io::Error::other("bad logview block header"));
            }
            let mut compressed = vec![0; compressed_len];
            data.read_exact(&mut compressed)?;
            if crc32fast::hash(&compressed) as usize != u32_at(&head, 12) {
                return Err(io::Error::other("logview block crc mismatch"));
            }
            let raw = zstd::bulk::decompress(&compressed, raw_len)?;
            let (at, len) = (u32_at(e, 16), u32_at(e, 20));
            if let Some(frame) = raw.get(at..at + len)
                && frame.windows(message_id.len()).any(|w| w == message_id.as_bytes())
            {
                return Ok(Some(frame.to_vec()));
            }
        }
    }
    Ok(None)
}

/// 把第一个深度为 0 的消息及其子孙写成嵌套 JSON，没有消息时是 `null`。不递归，因为树可以有 `MAX_DEPTH` 层。
pub fn render(messages: &[Message<'_>]) -> String {
    let mut out = String::new();
    let mut open = 0;
    for m in messages {
        let depth = m.depth as usize;
        if open > 0 {
            if depth == 0 {
                break;
            }
            out.push_str(&"]}".repeat(open - depth));
            if open > depth {
                out.push(',');
            }
        }
        let kind = match m.kind {
            Kind::Transaction => "transaction",
            Kind::Event => "event",
            Kind::Metric => "metric",
            Kind::Heartbeat => "heartbeat",
            Kind::Trace => "trace",
        };
        let [mtype, name, status, data] = [&m.mtype, &m.name, &m.status, &m.data].map(|s| serde_json::to_string(s).expect("string serializes"));
        let (timestamp, micros) = (m.timestamp_ms, m.duration_us);
        write!(out, r#"{{"kind":"{kind}","timestamp":{timestamp},"type":{mtype},"name":{name},"status":{status},"data":{data},"durationMicros":{micros},"children":["#)
            .expect("write to string");
        open = depth + 1;
    }
    if open == 0 {
        return "null".into();
    }
    out.push_str(&"]}".repeat(open));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use cat_protocol::{MAX_DEPTH, decode};
    use serde_json::{Value, json};

    fn frame(id: &str, pad: usize) -> Bytes {
        let mut p = b"NT1".to_vec();
        for s in ["d", "h", "ip", "g", "1", "t", id, "", "", ""] {
            p.push(s.len() as u8);
            p.extend_from_slice(s.as_bytes());
        }
        p.extend(std::iter::repeat_n(b'x', pad));
        let mut f = (p.len() as u32).to_be_bytes().to_vec();
        f.extend(p);
        f.into()
    }
    #[test]
    fn round_trip_restart_and_clean() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("100")).unwrap();
        for round in 0..2 {
            let (q, rx) = LogviewQueue::new(64 << 20);
            let d = dir.path().to_owned();
            let h = std::thread::spawn(move || run_writer(rx, d, || 499_490, || 24));
            for i in 0..3000 {
                assert!(q.offer(&format!("a-b-0a000001-499490-{}", round * 3000 + i), frame(&format!("a-b-0a000001-499490-{}", round * 3000 + i), 200), 499_490, 24));
            }
            assert!(!q.offer("bad", frame("bad", 1), 499_490, 24));
            assert!(!q.offer("d-1-400000-1", frame("d-1-400000-1", 1), 499_490, 24));
            assert_eq!(q.dropped(), 2);
            q.stop();
            h.join().unwrap();
            let f = OpenOptions::new().append(true).open(dir.path().join("499490/index.bin")).unwrap();
            (&f).write_all(b"torn").unwrap();
        }
        for i in [0, 2999, 3000, 5999] {
            let id = format!("a-b-0a000001-499490-{i}");
            assert_eq!(find(dir.path(), &id).unwrap().unwrap(), frame(&id, 200));
        }
        assert_eq!(find(dir.path(), "a-b-0a000001-499490-6000").unwrap(), None);
        assert_eq!(find(dir.path(), "a-b-0a000001-1-6000").unwrap(), None);
        assert!(!dir.path().join("100").exists());
        let (q, _rx) = LogviewQueue::new(2048);
        assert!(q.offer("d-1-499490-1", frame("d-1-499490-1", 1500), 499_490, 24));
        assert!(!q.offer("d-1-499490-2", frame("d-1-499490-2", 1500), 499_490, 24));
    }

    fn start_writer(dir: &Path) -> (LogviewQueue, std::thread::JoinHandle<()>) {
        let (q, rx) = LogviewQueue::new(64 << 20);
        let dir = dir.to_owned();
        (q, std::thread::spawn(move || run_writer(rx, dir, || 499_490, || 24)))
    }

    #[test]
    fn stored_frame_is_visible_while_the_writer_runs() {
        let dir = tempfile::tempdir().unwrap();
        let (q, writer) = start_writer(dir.path());
        assert!(q.offer("d-1-499490-1", frame("d-1-499490-1", 1), 499_490, 24));
        let started = Instant::now();
        while find(dir.path(), "d-1-499490-1").unwrap().is_none() {
            assert!(started.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(20));
        }
        q.stop();
        writer.join().unwrap();
        assert!(!q.offer("d-1-499490-2", frame("d-1-499490-2", 1), 499_490, 24));
    }

    #[test]
    fn corrupted_block_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let (q, writer) = start_writer(dir.path());
        assert!(q.offer("d-1-499490-1", frame("d-1-499490-1", 100), 499_490, 24));
        q.stop();
        writer.join().unwrap();
        let path = dir.path().join("499490/data.blk");
        let good = std::fs::read(&path).unwrap();
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 0xff;
            std::fs::write(&path, bad).unwrap();
            let found = find(dir.path(), "d-1-499490-1");
            // 压缩前长度（第 8 到 11 字节）只决定解压缓冲大小，改大后仍能读出原始帧。
            assert!(found.is_err() || (8..12).contains(&at) && found.unwrap().unwrap() == frame("d-1-499490-1", 100), "byte {at}");
        }
        std::fs::write(&path, &good[..good.len() - 1]).unwrap();
        assert!(find(dir.path(), "d-1-499490-1").is_err());
    }

    #[test]
    fn index_stays_aligned_after_a_failed_write() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = HourFile::open(&dir.path().join("499490")).unwrap();
        let budget = Arc::new(Semaphore::new(2));
        let push = |file: &mut HourFile, id: &str| file.push(fnv1a64(id.as_bytes()), &frame(id, 1), budget.clone().try_acquire_owned().unwrap());
        push(&mut file, "d-1-499490-1");
        file.index.write_all(b"torn").unwrap();
        let read_only = File::open(dir.path().join("499490/data.blk")).unwrap();
        let data = std::mem::replace(&mut file.data, read_only);
        assert!(file.flush().is_err());
        file.data = data;
        push(&mut file, "d-1-499490-2");
        file.flush().unwrap();
        assert_eq!(find(dir.path(), "d-1-499490-1").unwrap(), None);
        assert_eq!(find(dir.path(), "d-1-499490-2").unwrap().unwrap(), frame("d-1-499490-2", 1));
    }

    #[test]
    fn finds_entries_across_scan_boundaries() {
        for padding in [SCAN_BYTES / ENTRY - 2, SCAN_BYTES / ENTRY - 1, SCAN_BYTES / ENTRY, 2 * SCAN_BYTES / ENTRY] {
            let dir = tempfile::tempdir().unwrap();
            let mut file = HourFile::open(&dir.path().join("499490")).unwrap();
            let budget = Arc::new(Semaphore::new(3));
            let push = |file: &mut HourFile, id: &str, pad: usize| file.push(fnv1a64(id.as_bytes()), &frame(id, pad), budget.clone().try_acquire_owned().unwrap());
            push(&mut file, "d-1-499490-1", 1);
            push(&mut file, "d-1-499490-2", 1);
            file.flush().unwrap();
            file.index.write_all(&vec![0; padding * ENTRY]).unwrap();
            push(&mut file, "d-1-499490-2", 2);
            file.flush().unwrap();
            file.index.write_all(b"torn").unwrap();
            assert_eq!(find(dir.path(), "d-1-499490-1").unwrap().unwrap(), frame("d-1-499490-1", 1), "{padding}");
            assert_eq!(find(dir.path(), "d-1-499490-2").unwrap().unwrap(), frame("d-1-499490-2", 2), "{padding}");
            assert_eq!(find(dir.path(), "d-1-499490-3").unwrap(), None, "{padding}");
        }
    }

    #[test]
    fn renders_the_python_sample() {
        let hex = include_str!("../../protocol/tests/fixtures/py-t1.hex").trim();
        let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let tree = decode(&bytes[4..], 1_798_164_166_000, chrono_tz::Asia::Shanghai).unwrap();
        let event = |name: &str, status: &str, data: &str| json!({"kind": "event", "timestamp": 1_798_164_160_594_i64, "type": "Event", "name": name, "status": status, "data": data, "durationMicros": 0, "children": []});
        let expected = json!({
            "kind": "transaction", "timestamp": 1_798_164_160_594_i64, "type": "Trans", "name": "T1", "status": "0", "data": "ctx&foo=bar", "durationMicros": 12000,
            "children": [event("E1", "0", ""), event("E2", "failed", "中文 debug=1")],
        });
        assert_eq!(serde_json::from_str::<Value>(&render(&tree.messages)).unwrap(), expected);
    }

    fn message(depth: u32, name: &str) -> Message<'_> {
        Message { kind: Kind::Trace, depth, timestamp_ms: 1, mtype: "t".into(), name: name.into(), status: "0".into(), data: "".into(), duration_us: 0 }
    }

    fn outline(value: &Value) -> String {
        let children: Vec<String> = value["children"].as_array().unwrap().iter().map(outline).collect();
        format!("{}({})", value["name"].as_str().unwrap(), children.join(" "))
    }

    #[test]
    fn render_nests_the_first_root_only() {
        assert_eq!(render(&[]), "null");
        let messages = [(0, "a"), (1, "b"), (2, "c"), (3, "d"), (1, "e"), (1, "f"), (2, "g\"\n"), (0, "h"), (1, "i")].map(|(depth, name)| message(depth, name));
        assert_eq!(outline(&serde_json::from_str(&render(&messages)).unwrap()), "a(b(c(d())) e() f(g\"\n()))");
    }

    #[test]
    fn render_handles_the_depth_limit() {
        let messages: Vec<_> = (0..MAX_DEPTH as u32).map(|depth| message(depth, "n")).collect();
        let head = r#"{"kind":"trace","timestamp":1,"type":"t","name":"n","status":"0","data":"","durationMicros":0,"children":["#;
        assert_eq!(render(&messages), head.repeat(MAX_DEPTH) + &"]}".repeat(MAX_DEPTH));
    }
}
