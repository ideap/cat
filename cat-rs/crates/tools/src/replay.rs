use std::fs::File;
use std::io::{self, BufReader, BufWriter, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;

use crate::frame::MAX_FRAME;

#[derive(clap::Args)]
pub struct Args {
    /// mirror 用 --record 录制的文件
    #[arg(long)]
    file: PathBuf,
    #[arg(long)]
    tcp: String,
}

pub fn run(args: &Args) -> anyhow::Result<()> {
    let file = File::open(&args.file).with_context(|| format!("打开 {} 失败", args.file.display()))?;
    let stream = TcpStream::connect(&args.tcp).with_context(|| format!("连接 {} 失败", args.tcp))?;
    let frames = copy(BufReader::with_capacity(1 << 20, file), BufWriter::with_capacity(1 << 16, &stream))?;
    // 等服务端读完并关闭连接，否则进程退出时可能丢掉还没读的数据。
    stream.shutdown(Shutdown::Write)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let _ = (&stream).read(&mut [0]);
    println!("重放 {frames} 帧");
    Ok(())
}

fn copy(mut input: impl Read, mut output: impl Write) -> anyhow::Result<u64> {
    let mut frames = 0;
    let mut frame = Vec::new();
    loop {
        match read_frame(&mut input, &mut frame) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e).with_context(|| format!("读取第 {} 帧失败", frames + 1)),
        }
        output.write_all(&frame)?;
        frames += 1;
    }
    if !frame.is_empty() {
        eprintln!("文件末尾的帧不完整，已忽略");
    }
    output.flush()?;
    Ok(frames)
}

/// 正好在帧边界结束时，`frame` 为空。
fn read_frame(input: &mut impl Read, frame: &mut Vec<u8>) -> io::Result<()> {
    frame.clear();
    if input.take(4).read_to_end(frame)? < 4 {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    let len = u32::from_be_bytes(frame[..].try_into().expect("4 bytes")) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(io::Error::new(ErrorKind::InvalidData, format!("帧长度 {len} 不合法")));
    }
    if input.take(len as u64).read_to_end(frame)? < len { Err(ErrorKind::UnexpectedEof.into()) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_whole_frames_only() {
        let mut out = Vec::new();
        assert_eq!(copy(&b"\0\0\0\x02ab\0\0\0\x01c\0\0\0\x05de"[..], &mut out).unwrap(), 2);
        assert_eq!(out, b"\0\0\0\x02ab\0\0\0\x01c");
        assert_eq!(copy(&b"\0\0\0\x01a\0\0"[..], &mut Vec::new()).unwrap(), 1);
        assert_eq!(copy(&b""[..], &mut Vec::new()).unwrap(), 0);
        for bad in [b"\0\0\0\0", b"\x7f\xff\xff\xff"] {
            assert!(copy(&bad[..], &mut Vec::new()).is_err());
        }
    }
}
