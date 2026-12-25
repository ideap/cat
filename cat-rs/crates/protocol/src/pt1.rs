use crate::{DecodeError, Kind, MAX_DEPTH, Message, MessageTree};
use chrono::{NaiveDateTime, TimeZone};
use std::borrow::Cow;

const DATE_LEN: usize = "2026-12-25 10:02:45".len();

fn field<'a>(input: &mut &'a [u8], end: u8) -> Result<&'a [u8], DecodeError> {
    let at = input.iter().position(|b| *b == end).ok_or(DecodeError::Truncated)?;
    let (head, rest) = input.split_at(at);
    *input = &rest[1..];
    Ok(head)
}

/// C 客户端把 NULL 写成字面量 `null`。
fn text(raw: &[u8]) -> Cow<'_, str> {
    if raw == b"null" { Cow::Borrowed("") } else { String::from_utf8_lossy(raw) }
}

fn is_record_start(b: &[u8]) -> bool {
    b.first().is_some_and(|k| b"tTAEMHL".contains(k))
        && b.get(1..=DATE_LEN).is_some_and(|d| d.iter().zip(b"dddd-dd-dd dd:dd:dd").all(|(c, p)| if *p == b'd' { c.is_ascii_digit() } else { c == p }))
        && b.get(DATE_LEN + 1) == Some(&b'.')
}

/// C 编码器不转义 TAB 和换行，所以 data 的结尾是「`\t\n` 之后要么结束、要么是下一条记录」。
fn data<'a>(input: &mut &'a [u8]) -> Result<&'a [u8], DecodeError> {
    let mut from = 0;
    while let Some(at) = input[from..].windows(2).position(|w| w == b"\t\n") {
        let (end, next) = (from + at, from + at + 2);
        if next == input.len() || is_record_start(&input[next..]) {
            let head = &input[..end];
            *input = &input[next..];
            return Ok(head);
        }
        from = end + 1;
    }
    Err(DecodeError::Truncated)
}

/// 毫秒最多三位；3.1.0 的 libcatclient 会截掉末位，按左对齐补零。
fn local_ms(raw: &[u8]) -> Result<i64, DecodeError> {
    let bad = || DecodeError::Text(String::from_utf8_lossy(raw).into_owned());
    let s = std::str::from_utf8(raw).map_err(|_| bad())?;
    let (date, frac) = s.split_once('.').ok_or_else(bad)?;
    if frac.is_empty() || frac.len() > 3 {
        return Err(bad());
    }
    let millis = frac.parse::<i64>().map_err(|_| bad())? * [100, 10, 1][frac.len() - 1];
    let time = NaiveDateTime::parse_from_str(date, "%Y-%m-%d %H:%M:%S").map_err(|_| bad())?;
    Ok(time.and_utc().timestamp_millis() + millis)
}

fn to_utc(local: i64, zone: chrono_tz::Tz) -> i64 {
    let naive = chrono::DateTime::from_timestamp_millis(local).unwrap_or_default().naive_utc();
    zone.from_local_datetime(&naive).earliest().map_or(local, |t| t.timestamp_millis())
}

pub(crate) fn decode(body: &[u8], received_ms: i64, zone: chrono_tz::Tz) -> Result<MessageTree<'_>, DecodeError> {
    let mut c = body.strip_prefix(b"\t").ok_or(DecodeError::Truncated)?;
    let mut tree = MessageTree {
        domain: text(field(&mut c, b'\t')?),
        host_name: text(field(&mut c, b'\t')?),
        ip: text(field(&mut c, b'\t')?),
        thread_group: text(field(&mut c, b'\t')?),
        thread_id: text(field(&mut c, b'\t')?),
        thread_name: text(field(&mut c, b'\t')?),
        message_id: text(field(&mut c, b'\t')?),
        parent_message_id: text(field(&mut c, b'\t')?),
        root_message_id: text(field(&mut c, b'\t')?),
        session_token: text(field(&mut c, b'\n')?),
        messages: Vec::with_capacity(8),
    };
    let mut open: Vec<usize> = Vec::new();
    let mut last_local = None;
    while let Some((&record, rest)) = c.split_first() {
        c = rest;
        let local = local_ms(field(&mut c, b'\t')?)?;
        last_local = Some(local);
        let (mtype, name) = (text(field(&mut c, b'\t')?), text(field(&mut c, b'\t')?));
        let depth = open.len() as u32;
        let kind = match record {
            b't' => {
                if open.len() >= MAX_DEPTH {
                    return Err(DecodeError::TooDeep);
                }
                field(&mut c, b'\n')?;
                open.push(tree.messages.len());
                tree.messages.push(Message {
                    kind: Kind::Transaction,
                    depth,
                    timestamp_ms: local,
                    mtype,
                    name,
                    status: Cow::Borrowed("0"),
                    data: Cow::Borrowed(""),
                    duration_us: 0,
                });
                continue;
            }
            b'T' | b'A' => Kind::Transaction,
            b'E' => Kind::Event,
            b'M' => Kind::Metric,
            b'H' => Kind::Heartbeat,
            b'L' => Kind::Trace,
            other => return Err(DecodeError::Record(other)),
        };
        let status = text(field(&mut c, b'\t')?);
        let duration_us = if kind == Kind::Transaction {
            let raw = field(&mut c, b'\t')?;
            std::str::from_utf8(raw)
                .ok()
                .map(|s| s.trim_end_matches("us"))
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| DecodeError::Text(String::from_utf8_lossy(raw).into_owned()))?
        } else {
            0
        };
        let data = text(data(&mut c)?);
        if record == b'T' {
            let index = open.pop().ok_or(DecodeError::Unbalanced)?;
            let m = &mut tree.messages[index];
            (m.status, m.data, m.duration_us) = (status, data, duration_us);
        } else {
            tree.messages.push(Message { kind, depth, timestamp_ms: local, mtype, name, status, data, duration_us });
        }
    }
    if !open.is_empty() {
        return Err(DecodeError::Unbalanced);
    }
    if let Some(last) = last_local {
        let zone = if (to_utc(last, zone) - received_ms).abs() <= (last - received_ms).abs() { zone } else { chrono_tz::UTC };
        for m in &mut tree.messages {
            m.timestamp_ms = to_utc(m.timestamp_ms, zone);
        }
    }
    Ok(tree)
}
