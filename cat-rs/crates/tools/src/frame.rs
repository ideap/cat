use bytes::{Bytes, BytesMut};

/// 与服务端的单帧上限一致。
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

/// 取出一个完整的帧（含 4 字节长度前缀）。数据不够时返回 `None`，长度非法时返回该长度，此后流无法重新对齐。
pub fn split(buf: &mut BytesMut) -> Result<Option<Bytes>, usize> {
    let Some(head) = buf.first_chunk::<4>() else { return Ok(None) };
    let len = u32::from_be_bytes(*head) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(len);
    }
    Ok((buf.len() >= len + 4).then(|| buf.split_to(len + 4).freeze()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_only_whole_frames() {
        let mut buf = BytesMut::from(&b"\0\0\0\x02ab\0\0\0\x01"[..]);
        assert_eq!(split(&mut buf), Ok(Some(Bytes::from_static(b"\0\0\0\x02ab"))));
        assert_eq!(split(&mut buf), Ok(None));
        buf.extend_from_slice(b"c\0\0");
        assert_eq!(split(&mut buf), Ok(Some(Bytes::from_static(b"\0\0\0\x01c"))));
        assert_eq!(split(&mut buf), Ok(None));
        assert_eq!(split(&mut BytesMut::from(&[0; 4][..])), Err(0));
        assert_eq!(split(&mut BytesMut::from(&b"\x7f\xff\xff\xff"[..])), Err(0x7fff_ffff));
    }
}
