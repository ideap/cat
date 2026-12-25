use std::borrow::Cow;

mod nt1;
mod pt1;

pub const MAX_DEPTH: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Transaction,
    Event,
    Metric,
    Heartbeat,
    Trace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message<'a> {
    pub kind: Kind,
    pub depth: u32,
    pub timestamp_ms: i64,
    pub mtype: Cow<'a, str>,
    pub name: Cow<'a, str>,
    pub status: Cow<'a, str>,
    pub data: Cow<'a, str>,
    pub duration_us: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MessageTree<'a> {
    pub domain: Cow<'a, str>,
    pub host_name: Cow<'a, str>,
    pub ip: Cow<'a, str>,
    pub thread_group: Cow<'a, str>,
    pub thread_id: Cow<'a, str>,
    pub thread_name: Cow<'a, str>,
    pub message_id: Cow<'a, str>,
    pub parent_message_id: Cow<'a, str>,
    pub root_message_id: Cow<'a, str>,
    pub session_token: Cow<'a, str>,
    pub messages: Vec<Message<'a>>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    #[error("payload truncated")]
    Truncated,
    #[error("malformed varint")]
    Varint,
    #[error("unsupported codec {0:?}")]
    Codec(String),
    #[error("unknown record {0:#04x}")]
    Record(u8),
    #[error("unbalanced transaction")]
    Unbalanced,
    #[error("nesting deeper than {MAX_DEPTH}")]
    TooDeep,
    #[error("bad text field: {0}")]
    Text(String),
}

pub fn decode<'a>(payload: &'a [u8], received_ms: i64, pt1_zone: chrono_tz::Tz) -> Result<MessageTree<'a>, DecodeError> {
    match payload.get(..3) {
        Some(b"NT1") => nt1::decode(&payload[3..]),
        Some(b"PT1") => pt1::decode(&payload[3..], received_ms, pt1_zone),
        Some(other) => Err(DecodeError::Codec(String::from_utf8_lossy(other).into_owned())),
        None => Err(DecodeError::Truncated),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct MessageId<'a> {
    pub domain: &'a str,
    pub ip_hex: &'a str,
    pub hour: i64,
    pub index: u32,
}

impl<'a> MessageId<'a> {
    pub fn parse(id: &'a str) -> Option<Self> {
        let mut parts = id.rsplitn(4, '-');
        let index = parts.next()?.parse().ok()?;
        let hour = parts.next()?.parse().ok()?;
        let ip_hex = parts.next()?;
        let domain = parts.next().filter(|d| !d.is_empty())?;
        Some(Self { domain, ip_hex, hour, index })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Batch {
    pub count: u64,
    pub fail: u64,
    pub sum_ms: u64,
    pub durations: Vec<(u32, u64)>,
}

/// `@count;fail` 或 `@count;fail;sumMs;bucket,n|bucket,n[;long]`。不完全匹配时返回 None，按普通消息处理。
pub fn parse_batch(kind: Kind, data: &str) -> Option<Batch> {
    let parts: Vec<&str> = data.strip_prefix('@')?.split(';').collect();
    let count = parts.first()?.parse().ok()?;
    let fail = parts.get(1)?.parse().ok()?;
    match (kind, parts.len()) {
        (Kind::Event, 2) => Some(Batch { count, fail, sum_ms: 0, durations: Vec::new() }),
        (Kind::Transaction, 4 | 5) => {
            let durations = parts[3]
                .split('|')
                .filter(|s| !s.is_empty())
                .map(|s| {
                    let (b, n) = s.split_once(',')?;
                    Some((b.parse().ok()?, n.parse().ok()?))
                })
                .collect::<Option<Vec<_>>>()?;
            Some(Batch { count, fail, sum_ms: parts[2].parse().ok()?, durations })
        }
        _ => None,
    }
}

/// 与 Java 客户端及旧服务端一致的耗时分桶，单位毫秒。C 客户端从 2 秒起按 200 毫秒分桶，它的批量数据会带来更细的桶。
pub fn duration_bucket(ms: u64) -> u32 {
    let value = match ms {
        0 => 1,
        1..20 => ms,
        20..200 => ms - ms % 5,
        200..500 => ms - ms % 20,
        500..2_000 => ms - ms % 50,
        2_000..20_000 => ms - ms % 500,
        20_000..1_000_000 => ms - ms % 10_000,
        1_000_000..=3_600_000 => {
            let mut k = 524_288;
            while k < ms {
                k <<= 1;
            }
            k
        }
        _ => 3_600_000,
    };
    value as u32
}

/// URL 段首字符与其后字符都属于 `0-9 . - ,` 时替换为 `{num}`；结尾的 `/` 保留。
pub fn normalize_url(url: &str) -> Cow<'_, str> {
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b','));
    if !url.split('/').skip(1).any(numeric) {
        return Cow::Borrowed(url);
    }
    let mut parts = url.split('/');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push('/');
        out.push_str(if numeric(part) { "{num}" } else { part });
    }
    Cow::Owned(out)
}
