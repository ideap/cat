use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use cat_server::{app, config::Settings};
use tokio::signal::unix::{SignalKind, signal};
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;

fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => start(Settings::from_env()?),
        [command] if command == "healthcheck" => healthcheck(Settings::from_env()?.http_port),
        _ => bail!("用法: cat-server [healthcheck]"),
    }
}

fn start(settings: Settings) -> anyhow::Result<()> {
    init_logging()?;
    tracing::info!(
        tcp_port = settings.tcp_port,
        http_port = settings.http_port,
        timezone = %settings.timezone,
        logview_dir = %settings.logview_dir.display(),
        web_dir = %settings.web_dir.display(),
        defaults = ?settings.defaults,
        "配置已加载"
    );
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let result = runtime.block_on(async {
        let (mut terminate, mut interrupt) = (signal(SignalKind::terminate())?, signal(SignalKind::interrupt())?);
        let shutdown = CancellationToken::new();
        let on_signal = shutdown.clone();
        tokio::spawn(async move {
            tokio::select! { _ = terminate.recv() => {}, _ = interrupt.recv() => {} }
            tracing::info!("收到停机信号");
            on_signal.cancel();
        });
        app::run(settings, shutdown).await
    });
    // 直接 drop 会一直等阻塞线程池，磁盘或 DNS 卡住时进程退不出去。
    runtime.shutdown_background();
    result
}

fn init_logging() -> anyhow::Result<()> {
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into());
    let filter = EnvFilter::try_new(filter).context("RUST_LOG 无效")?;
    tracing_subscriber::fmt().with_env_filter(filter).with_ansi(std::io::stdout().is_terminal()).init();
    Ok(())
}

fn healthcheck(port: u16) -> anyhow::Result<()> {
    let timeout = Duration::from_secs(2);
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.write_all(b"GET /health/ready HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")?;
    let mut status = String::new();
    BufReader::new(stream).read_line(&mut status)?;
    ensure!(status.split(' ').nth(1) == Some("200"), "/health/ready 返回 {:?}", status.trim_end());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn check_against(response: &'static str) -> anyhow::Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut stream = listener.accept().unwrap().0;
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                reader.read_line(&mut request).unwrap();
            }
            stream.write_all(response.as_bytes()).unwrap();
            request
        });
        let result = healthcheck(port);
        assert!(server.join().unwrap().starts_with("GET /health/ready HTTP/1.1\r\n"));
        result
    }

    #[test]
    fn healthcheck_follows_ready_status() {
        assert!(check_against("HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n").is_ok());
        assert!(check_against("HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\n\r\n").is_err());
    }
}
