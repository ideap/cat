use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use serde::de::DeserializeOwned;
use serde_json::Value;

const TIMEOUT: Duration = Duration::from_secs(30);

/// 后端的 HTTP 地址，形如 `http://127.0.0.1:8080`。
#[derive(Debug, Clone)]
pub struct Backend(String);

impl std::str::FromStr for Backend {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let authority = text.strip_prefix("http://").ok_or("必须以 http:// 开头")?.trim_end_matches('/');
        if authority.is_empty() || authority.contains('/') {
            return Err("只能是 http://主机:端口".into());
        }
        Ok(Self(if authority.contains(':') { authority.to_owned() } else { format!("{authority}:80") }))
    }
}

impl Backend {
    /// 返回 `Response` 里的 `data`；`code` 为 1（找不到）时返回 `None`。
    pub fn find<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> anyhow::Result<Option<T>> {
        let query: Vec<String> = query.iter().map(|(name, value)| format!("{name}={}", encode(value))).collect();
        let target = if query.is_empty() { path.to_owned() } else { format!("{path}?{}", query.join("&")) };
        self.request(&target).with_context(|| format!("http://{}{target}", self.0))
    }

    pub fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> anyhow::Result<T> {
        self.find(path, query)?.with_context(|| format!("http://{}{path} 没有返回数据", self.0))
    }

    /// 用 HTTP/1.0，这样响应不会分块，读到连接关闭即可。
    fn request<T: DeserializeOwned>(&self, target: &str) -> anyhow::Result<Option<T>> {
        let address = self.0.to_socket_addrs()?.next().context("无法解析地址")?;
        let mut stream = TcpStream::connect_timeout(&address, TIMEOUT)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.write_all(format!("GET {target} HTTP/1.0\r\nHost: {}\r\nConnection: close\r\n\r\n", self.0).as_bytes())?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response)?;
        let split = response.windows(4).position(|w| w == b"\r\n\r\n").context("响应不完整")?;
        let head = String::from_utf8_lossy(&response[..split]);
        let status = head.split(' ').nth(1).unwrap_or_default();
        ensure!(status == "200", "HTTP 状态 {status}");
        let mut body: Value = serde_json::from_slice(&response[split + 4..])?;
        match body["code"].as_i64() {
            Some(0) => Ok(Some(serde_json::from_value(body["data"].take())?)),
            Some(1) => Ok(None),
            _ => bail!("接口返回错误: {}", body["message"]),
        }
    }
}

fn encode(value: &str) -> String {
    value.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::net::TcpListener;

    /// 对每个请求调用 `answer(请求路径)`，返回响应体。
    pub fn serve(answer: impl Fn(&str) -> String + Send + 'static) -> Backend {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                let request = String::from_utf8(request).unwrap();
                write!(stream, "HTTP/1.1 200 OK\r\n\r\n{}", answer(request.split(' ').nth(1).unwrap())).unwrap();
            }
        });
        format!("http://{address}").parse().unwrap()
    }

    #[test]
    fn reads_the_response_envelope() {
        let backend = serve(|path| match path {
            "/ok?d=a%20%2F%E4%B8%AD" => r#"{"code":0,"message":"ok","data":[1]}"#.into(),
            "/missing" => r#"{"code":1,"message":"not found"}"#.into(),
            _ => r#"{"code":400,"message":"bad"}"#.into(),
        });
        assert_eq!(backend.get::<Vec<i32>>("/ok", &[("d", "a /中")]).unwrap(), [1]);
        assert_eq!(backend.find::<Value>("/missing", &[]).unwrap(), None);
        assert!(backend.get::<Value>("/missing", &[]).is_err());
        assert!(format!("{:#}", backend.find::<Value>("/bad", &[]).unwrap_err()).contains("bad"));
    }

    #[test]
    fn rejects_other_urls() {
        for text in ["127.0.0.1:8080", "https://a", "http://", "http://a/b"] {
            assert!(text.parse::<Backend>().is_err(), "{text}");
        }
        assert_eq!("http://cat/".parse::<Backend>().unwrap().0, "cat:80");
    }
}
