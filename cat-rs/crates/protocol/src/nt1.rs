use crate::{DecodeError, Kind, MAX_DEPTH, Message, MessageTree};
use std::borrow::Cow;

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn byte(&mut self) -> Result<u8, DecodeError> {
        let (first, rest) = self.0.split_first().ok_or(DecodeError::Truncated)?;
        self.0 = rest;
        Ok(*first)
    }

    fn varint(&mut self) -> Result<u64, DecodeError> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            if shift == 63 && byte > 1 {
                return Err(DecodeError::Varint);
            }
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(DecodeError::Varint)
    }

    fn string(&mut self) -> Result<Cow<'a, str>, DecodeError> {
        let len = usize::try_from(self.varint()?).map_err(|_| DecodeError::Truncated)?;
        let (head, rest) = self.0.split_at_checked(len).ok_or(DecodeError::Truncated)?;
        self.0 = rest;
        Ok(String::from_utf8_lossy(head))
    }
}

pub(crate) fn decode(body: &[u8]) -> Result<MessageTree<'_>, DecodeError> {
    let mut c = Cursor(body);
    let mut tree = MessageTree {
        domain: c.string()?,
        host_name: c.string()?,
        ip: c.string()?,
        thread_group: c.string()?,
        thread_id: c.string()?,
        thread_name: c.string()?,
        message_id: c.string()?,
        parent_message_id: c.string()?,
        root_message_id: c.string()?,
        session_token: c.string()?,
        messages: Vec::with_capacity(16),
    };
    let mut open: Vec<usize> = Vec::new();
    while !c.0.is_empty() {
        let record = c.byte()?;
        let depth = open.len() as u32;
        let kind = match record {
            b't' => {
                if open.len() >= MAX_DEPTH {
                    return Err(DecodeError::TooDeep);
                }
                open.push(tree.messages.len());
                tree.messages.push(Message {
                    kind: Kind::Transaction,
                    depth,
                    timestamp_ms: c.varint()? as i64,
                    mtype: c.string()?,
                    name: c.string()?,
                    status: Cow::Borrowed("0"),
                    data: Cow::Borrowed(""),
                    duration_us: 0,
                });
                continue;
            }
            b'T' => {
                let index = open.pop().ok_or(DecodeError::Unbalanced)?;
                let (status, data, duration_us) = (c.string()?, c.string()?, c.varint()?);
                let m = &mut tree.messages[index];
                (m.status, m.data, m.duration_us) = (status, data, duration_us);
                continue;
            }
            b'E' => Kind::Event,
            b'M' => Kind::Metric,
            b'H' => Kind::Heartbeat,
            b'L' => Kind::Trace,
            other => return Err(DecodeError::Record(other)),
        };
        tree.messages.push(Message {
            kind,
            depth,
            timestamp_ms: c.varint()? as i64,
            mtype: c.string()?,
            name: c.string()?,
            status: c.string()?,
            data: c.string()?,
            duration_us: 0,
        });
    }
    if open.is_empty() { Ok(tree) } else { Err(DecodeError::Unbalanced) }
}
