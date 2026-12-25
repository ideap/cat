use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::Context;
use bytes::{Bytes, BytesMut};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::{Instant, sleep, timeout};

use crate::frame;

#[derive(clap::Args)]
pub struct Args {
    #[arg(long, default_value = "0.0.0.0:2280")]
    listen: String,
    /// 主后端，双向转发，客户端只受它影响
    #[arg(long)]
    primary: String,
    /// 副后端，只接收副本，断开或变慢时丢弃
    #[arg(long)]
    secondary: String,
    /// 录制文件，必须不存在
    #[arg(long)]
    record: Option<PathBuf>,
}

const BUDGET_KIB: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
const REPORT_EVERY: Duration = Duration::from_secs(10);

type Queued = (Bytes, OwnedSemaphorePermit);

/// 一份副本的去向。待发送的数据有上限，满了就丢弃并计数，绝不等待。
#[derive(Clone)]
struct Lane {
    budget: Arc<Semaphore>,
    dropped: Arc<AtomicU64>,
}

impl Lane {
    fn new() -> Self {
        Self { budget: Arc::new(Semaphore::new(BUDGET_KIB)), dropped: Arc::default() }
    }

    fn offer(&self, frame: &Bytes, send: impl FnOnce(Queued) -> bool) {
        let permit = self.budget.clone().try_acquire_many_owned((frame.len() / 1024 + 1) as u32);
        if !permit.is_ok_and(|p| send((frame.clone(), p))) {
            self.drop_frame();
        }
    }

    fn drop_frame(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

struct Mirror {
    primary: String,
    secondary: String,
    recorder: Option<std::sync::mpsc::Sender<Option<Queued>>>,
    to_secondary: Lane,
    to_file: Lane,
    frames: AtomicU64,
}

impl Mirror {
    fn summary(&self) -> String {
        let count = |n: &AtomicU64| n.load(Ordering::Relaxed);
        let recorded = if self.recorder.is_some() { format!("  录制丢弃 {}", count(&self.to_file.dropped)) } else { String::new() };
        format!("帧数 {}  副后端丢弃 {}{recorded}", count(&self.frames), count(&self.to_secondary.dropped))
    }
}

pub fn run(args: Args) -> anyhow::Result<()> {
    tokio::runtime::Runtime::new()?.block_on(async {
        let listener = TcpListener::bind(&args.listen).await.with_context(|| format!("监听 {} 失败", args.listen))?;
        println!("监听 {}，主后端 {}，副后端 {}", args.listen, args.primary, args.secondary);
        let (mut interrupt, mut terminate) = (signal(SignalKind::interrupt())?, signal(SignalKind::terminate())?);
        serve(listener, args, async {
            tokio::select! { _ = interrupt.recv() => {}, _ = terminate.recv() => {} }
        })
        .await
    })
}

async fn serve(listener: TcpListener, args: Args, stop: impl Future<Output = ()>) -> anyhow::Result<()> {
    let (recorder, writer) = match &args.record {
        Some(path) => {
            let file = OpenOptions::new().write(true).create_new(true).open(path).with_context(|| format!("创建 {} 失败", path.display()))?;
            let (tx, rx) = std::sync::mpsc::channel();
            (Some(tx), Some((rx, file)))
        }
        None => (None, None),
    };
    let mirror =
        Arc::new(Mirror { primary: args.primary, secondary: args.secondary, recorder, to_secondary: Lane::new(), to_file: Lane::new(), frames: AtomicU64::new(0) });
    let writer = writer.map(|(rx, file)| {
        let lane = mirror.to_file.clone();
        std::thread::spawn(move || record(&rx, file, &lane))
    });
    let accept = async {
        loop {
            match listener.accept().await {
                Ok((client, _)) => {
                    tokio::spawn(forward(client, mirror.clone()));
                }
                Err(e) => {
                    eprintln!("接受连接失败: {e}");
                    sleep(Duration::from_millis(50)).await;
                }
            }
        }
    };
    let report = async {
        let mut last = mirror.summary();
        loop {
            sleep(REPORT_EVERY).await;
            let now = mirror.summary();
            if now != last {
                println!("{now}");
                last = now;
            }
        }
    };
    tokio::select! { () = stop => {}, () = accept => {}, () = report => {} }
    if let (Some(tx), Some(writer)) = (&mirror.recorder, writer) {
        let _ = tx.send(None);
        let _ = tokio::task::spawn_blocking(move || writer.join()).await;
    }
    println!("{}", mirror.summary());
    Ok(())
}

/// 客户端的字节先原样写给主后端，再按完整的帧交给副本，所以副本再慢也不影响主链路。
async fn forward(client: TcpStream, mirror: Arc<Mirror>) {
    let primary = match TcpStream::connect(&mirror.primary).await {
        Ok(s) => s,
        Err(e) => return eprintln!("连接主后端失败: {e}"),
    };
    let _ = (client.set_nodelay(true), primary.set_nodelay(true));
    let ((mut client_in, mut client_out), (mut primary_in, mut primary_out)) = (client.into_split(), primary.into_split());
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(feed_secondary(rx, mirror.clone()));
    let upstream = async move {
        let mut chunk = vec![0; 64 * 1024];
        let mut pending = BytesMut::new();
        let mut aligned = true;
        while let Ok(n @ 1..) = client_in.read(&mut chunk).await {
            if primary_out.write_all(&chunk[..n]).await.is_err() {
                break;
            }
            if aligned {
                pending.extend_from_slice(&chunk[..n]);
                aligned = copy_frames(&mut pending, &mirror, &tx);
            }
        }
        let _ = primary_out.shutdown().await;
    };
    let downstream = tokio::io::copy(&mut primary_in, &mut client_out);
    tokio::pin!(upstream, downstream);
    tokio::select! {
        () = &mut upstream => { let _ = timeout(DRAIN_TIMEOUT, downstream).await; }
        _ = &mut downstream => {}
    }
}

/// 返回 `false` 表示帧长度非法，这条连接的后续数据不再复制。
fn copy_frames(pending: &mut BytesMut, mirror: &Mirror, secondary: &mpsc::UnboundedSender<Queued>) -> bool {
    loop {
        match frame::split(pending) {
            Ok(Some(frame)) => {
                mirror.frames.fetch_add(1, Ordering::Relaxed);
                mirror.to_secondary.offer(&frame, |q| secondary.send(q).is_ok());
                if let Some(recorder) = &mirror.recorder {
                    mirror.to_file.offer(&frame, |q| recorder.send(Some(q)).is_ok());
                }
            }
            Ok(None) => return true,
            Err(len) => {
                eprintln!("帧长度 {len} 不合法，停止复制这条连接");
                // 把非法的长度也发给副后端，让它和主后端一样计一次丢失并断开。
                mirror.to_secondary.offer(&pending.split_to(4).freeze(), |q| secondary.send(q).is_ok());
                return false;
            }
        }
    }
}

/// 每条客户端连接对应一条副后端连接。只按整帧发送，所以重连后自然从帧边界开始。
async fn feed_secondary(mut frames: mpsc::UnboundedReceiver<Queued>, mirror: Arc<Mirror>) {
    let mut connection: Option<TcpStream> = None;
    let mut retry_at = Instant::now();
    while let Some((frame, _permit)) = frames.recv().await {
        if connection.as_ref().is_some_and(is_closed) {
            connection = None;
        }
        if connection.is_none() && Instant::now() >= retry_at {
            connection = timeout(CONNECT_TIMEOUT, TcpStream::connect(&mirror.secondary)).await.ok().and_then(Result::ok);
            retry_at = Instant::now() + CONNECT_TIMEOUT;
        }
        let sent = match &mut connection {
            Some(s) => matches!(timeout(WRITE_TIMEOUT, s.write_all(&frame)).await, Ok(Ok(()))),
            None => false,
        };
        if !sent {
            connection = None;
            mirror.to_secondary.drop_frame();
        }
    }
}

/// 服务端从不回数据，能读到 EOF 或错误就是对方已断开。不检查的话，断开后的第一次写入仍会成功，那一帧会漏计。
fn is_closed(stream: &TcpStream) -> bool {
    match stream.try_read(&mut [0; 64]) {
        Ok(n) => n == 0,
        Err(e) => e.kind() != std::io::ErrorKind::WouldBlock,
    }
}

fn record(frames: &std::sync::mpsc::Receiver<Option<Queued>>, file: File, lane: &Lane) {
    let mut out = BufWriter::with_capacity(1 << 20, file);
    // 写失败后文件可能停在半帧，继续写会错位。
    let mut failed = false;
    let mut check = |result: std::io::Result<()>| {
        if let Err(e) = result
            && !std::mem::replace(&mut failed, true)
        {
            eprintln!("录制失败，之后的帧不再写入文件: {e}");
        }
        !failed
    };
    loop {
        let next = frames.try_recv().or_else(|_| {
            // 队列空了就落盘，这样进程被强杀时最多丢正在写的部分。
            check(out.flush());
            frames.recv()
        });
        let Ok(Some((frame, _permit))) = next else { break };
        if !(check(Ok(())) && check(out.write_all(&frame))) {
            lane.drop_frame();
        }
    }
    check(out.flush());
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    fn frame(body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32).to_be_bytes()[..], body].concat()
    }

    struct Running {
        address: std::net::SocketAddr,
        stop: oneshot::Sender<()>,
        task: tokio::task::JoinHandle<anyhow::Result<()>>,
    }

    async fn start(primary: &TcpListener, secondary: String, record: Option<PathBuf>) -> Running {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel();
        let args = Args { listen: String::new(), primary: primary.local_addr().unwrap().to_string(), secondary, record };
        let task = tokio::spawn(serve(listener, args, async {
            let _ = stopped.await;
        }));
        Running { address, stop, task }
    }

    async fn read_n(stream: &mut TcpStream, n: usize) -> Vec<u8> {
        let mut out = vec![0; n];
        timeout(Duration::from_secs(10), stream.read_exact(&mut out)).await.expect("timed out").unwrap();
        out
    }

    #[tokio::test]
    async fn copies_to_both_backends_and_the_file() {
        let (primary, secondary) = (TcpListener::bind("127.0.0.1:0").await.unwrap(), TcpListener::bind("127.0.0.1:0").await.unwrap());
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("frames");
        let mirror = start(&primary, secondary.local_addr().unwrap().to_string(), Some(file.clone())).await;
        let mut client = TcpStream::connect(mirror.address).await.unwrap();
        let (mut p, _) = primary.accept().await.unwrap();
        let sent = [frame(b"one"), frame(&vec![7; 200_000]), frame(b"three")].concat();
        for part in sent.chunks(70_001) {
            client.write_all(part).await.unwrap();
        }
        client.write_all(b"\0\0").await.unwrap();
        assert_eq!(read_n(&mut p, sent.len() + 2).await, [&sent[..], b"\0\0"].concat());
        let (mut s, _) = secondary.accept().await.unwrap();
        assert_eq!(read_n(&mut s, sent.len()).await, sent);
        p.write_all(b"reply").await.unwrap();
        assert_eq!(read_n(&mut client, 5).await, b"reply");
        drop(client);
        assert_eq!(p.read(&mut [0; 8]).await.unwrap(), 0);
        assert_eq!(s.read(&mut [0; 8]).await.unwrap(), 0);
        mirror.stop.send(()).unwrap();
        mirror.task.await.unwrap().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), sent);
    }

    #[tokio::test]
    async fn invalid_length_reaches_the_secondary_but_not_the_file() {
        let (primary, secondary) = (TcpListener::bind("127.0.0.1:0").await.unwrap(), TcpListener::bind("127.0.0.1:0").await.unwrap());
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("frames");
        let mirror = start(&primary, secondary.local_addr().unwrap().to_string(), Some(file.clone())).await;
        let mut client = TcpStream::connect(mirror.address).await.unwrap();
        let sent = [frame(b"one"), b"HEAD / HTTP/1.0\r\n\r\n".to_vec()].concat();
        client.write_all(&sent).await.unwrap();
        let (mut p, _) = primary.accept().await.unwrap();
        assert_eq!(read_n(&mut p, sent.len()).await, sent);
        let (mut s, _) = secondary.accept().await.unwrap();
        assert_eq!(read_n(&mut s, 11).await, [frame(b"one"), b"HEAD".to_vec()].concat());
        mirror.stop.send(()).unwrap();
        mirror.task.await.unwrap().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), frame(b"one"));
    }

    #[tokio::test]
    async fn stuck_secondary_does_not_slow_the_primary() {
        let (primary, secondary) = (TcpListener::bind("127.0.0.1:0").await.unwrap(), TcpListener::bind("127.0.0.1:0").await.unwrap());
        let mirror = start(&primary, secondary.local_addr().unwrap().to_string(), None).await;
        let mut client = TcpStream::connect(mirror.address).await.unwrap();
        let (mut p, _) = primary.accept().await.unwrap();
        // 副后端接受连接但从不读取；总量远超 64 MiB 的待发送上限。
        let big = frame(&vec![1; 1 << 20]);
        let writer = tokio::spawn(async move {
            for _ in 0..200 {
                client.write_all(&big).await.unwrap();
            }
            client
        });
        let started = Instant::now();
        for _ in 0..200 {
            read_n(&mut p, (1 << 20) + 4).await;
        }
        assert!(started.elapsed() < WRITE_TIMEOUT, "{:?}", started.elapsed());
        drop(writer.await.unwrap());
        drop(secondary);
    }

    #[tokio::test]
    async fn secondary_resumes_at_a_frame_boundary() {
        let primary = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let secondary = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = secondary.local_addr().unwrap();
        let mirror = start(&primary, address.to_string(), None).await;
        let mut client = TcpStream::connect(mirror.address).await.unwrap();
        let (_p, _) = primary.accept().await.unwrap();
        client.write_all(&frame(b"first")).await.unwrap();
        let (mut s, _) = secondary.accept().await.unwrap();
        assert_eq!(read_n(&mut s, 9).await, frame(b"first"));
        drop((s, secondary));
        client.write_all(&frame(b"lost")).await.unwrap();
        sleep(Duration::from_millis(200)).await;
        let secondary = TcpListener::bind(address).await.unwrap();
        let feeding = tokio::spawn(async move {
            for i in 0u32.. {
                if client.write_all(&frame(&i.to_be_bytes())).await.is_err() {
                    break;
                }
                sleep(Duration::from_millis(20)).await;
            }
        });
        let (mut s, _) = timeout(Duration::from_secs(10), secondary.accept()).await.unwrap().unwrap();
        let mut numbers = Vec::new();
        for _ in 0..3 {
            let bytes = read_n(&mut s, 8).await;
            assert_eq!(bytes[..4], 4u32.to_be_bytes());
            numbers.push(u32::from_be_bytes(bytes[4..].try_into().unwrap()));
        }
        assert!(numbers.is_sorted_by(|a, b| a + 1 == *b), "{numbers:?}");
        feeding.abort();
    }
}
