use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::Path;

use cat_protocol::{Batch, DecodeError, Kind, MAX_DEPTH, MessageId, MessageTree, decode, duration_bucket, normalize_url, parse_batch};
use chrono_tz::Asia::Shanghai;

const RECEIVED_MS: i64 = 1_798_164_166_000;

/// 真实客户端抓包的期望结果，每段以 `== 样本名` 开头，缩进表示层级。
const EXPECTED: &str = include_str!("fixtures/expected.txt");

fn fixtures() -> impl Iterator<Item = (&'static str, &'static str)> {
    EXPECTED.split("== ").skip(1).map(|section| section.split_once('\n').unwrap())
}

fn frame(name: &str) -> Vec<u8> {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/{name}.hex"))).unwrap();
    text.trim().as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
}

fn decode_payload(payload: &[u8]) -> Result<MessageTree<'_>, DecodeError> {
    decode(payload, Shanghai)
}

fn render(tree: &MessageTree) -> String {
    let header = [
        &tree.domain,
        &tree.host_name,
        &tree.ip,
        &tree.thread_group,
        &tree.thread_id,
        &tree.thread_name,
        &tree.message_id,
        &tree.parent_message_id,
        &tree.root_message_id,
    ];
    let mut out = header.map(|field| field.as_ref()).join("|") + "\n";
    for m in &tree.messages {
        let indent = "  ".repeat(m.depth as usize);
        writeln!(out, "{indent}{:?} {} {}/{} st={} us={} data={:?}", m.kind, m.timestamp_ms, m.mtype, m.name, m.status, m.duration_us, m.data).unwrap();
    }
    out
}

#[test]
fn every_fixture_has_an_expectation() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let files: BTreeSet<String> = std::fs::read_dir(dir).unwrap().filter_map(|e| e.unwrap().file_name().to_str()?.strip_suffix(".hex").map(str::to_owned)).collect();
    assert_eq!(files.len(), 11);
    assert_eq!(files, fixtures().map(|(name, _)| name.to_owned()).collect());
}

#[test]
fn samples_decode_as_expected() {
    for (name, expected) in fixtures() {
        let frame = frame(name);
        let (length, payload) = frame.split_at(4);
        assert_eq!(u32::from_be_bytes(length.try_into().unwrap()) as usize, payload.len(), "{name}");
        let tree = decode_payload(payload).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(render(&tree), expected, "{name}");
        assert_eq!(tree.session_token, "", "{name}");
    }
}

#[test]
fn truncated_samples_never_panic() {
    for (name, _) in fixtures() {
        let frame = frame(name);
        for end in 4..frame.len() {
            let _ = decode_payload(&frame[4..end]);
        }
        assert!(decode_payload(&frame[4..frame.len() - 1]).is_err(), "{name}");
    }
}

fn nt1(records: &[u8]) -> Vec<u8> {
    [b"NT1".as_slice(), &[0; 10], records].concat()
}

#[test]
fn nt1_rejects_malformed_frames() {
    for (records, error) in [
        (b"Z".to_vec(), DecodeError::Record(b'Z')),
        (b"T\0\0\0".to_vec(), DecodeError::Unbalanced),
        (b"t\0\0\0".to_vec(), DecodeError::Unbalanced),
        (b"E\0\xff\xff\xff\xff\x0f".to_vec(), DecodeError::Truncated),
        (b"t\0\0\0".repeat(200_000), DecodeError::TooDeep),
        ([b"E".as_slice(), &[0xff; 9], b"\x02"].concat(), DecodeError::Varint),
        ([b"E".as_slice(), &[0xff; 10]].concat(), DecodeError::Varint),
    ] {
        assert_eq!(decode_payload(&nt1(&records)).unwrap_err(), error);
    }
}

#[test]
fn unsupported_codecs_are_rejected() {
    assert_eq!(decode_payload(b"NM1").unwrap_err(), DecodeError::Codec("NM1".into()));
    for payload in [b"".as_slice(), b"NT", b"NT1", b"PT1"] {
        assert_eq!(decode_payload(payload).unwrap_err(), DecodeError::Truncated);
    }
}

#[test]
fn nt1_accepts_the_depth_limit() {
    let records = [b"t\0\0\0".repeat(MAX_DEPTH), b"T\0\0\0".repeat(MAX_DEPTH)].concat();
    let payload = nt1(&records);
    let tree = decode_payload(&payload).unwrap();
    assert_eq!(tree.messages.len(), MAX_DEPTH);
    assert_eq!(tree.messages[MAX_DEPTH - 1].depth as usize, MAX_DEPTH - 1);
}

#[test]
fn nt1_replaces_invalid_utf8() {
    let payload = nt1(b"E\0\x01\xff\0\0\0");
    assert_eq!(decode_payload(&payload).unwrap().messages[0].mtype, "\u{fffd}");
}

fn pt1(records: &str) -> Vec<u8> {
    format!("PT1\td\th\ti\tg\t1\tn\tid\tnull\tnull\tnull\n{records}").into_bytes()
}

#[test]
fn pt1_pads_milliseconds_on_the_right() {
    for (fraction, expected) in [("1", 100), ("18", 180), ("187", 187), ("007", 7)] {
        let payload = pt1(&format!("E2026-12-25 10:02:46.{fraction}\tt\tn\t0\t\t\n"));
        assert_eq!(decode_payload(&payload).unwrap().messages[0].timestamp_ms, RECEIVED_MS + expected);
    }
    for time in ["2026-12-25 10:02:46", "2026-12-25 10:02:46.", "2026-12-25 10:02:46.1234", "2026-13-25 10:02:46.18"] {
        assert!(matches!(decode_payload(&pt1(&format!("E{time}\tt\tn\t0\t\t\n"))), Err(DecodeError::Text(_))), "{time}");
    }
}

#[test]
fn pt1_data_ends_only_before_a_record() {
    let payload = pt1("t2026-12-25 10:02:46.18\tT\tn\t\nE2026-12-25 10:02:46.18\tt\tn\t0\ta\t\nEb\t\n\t\nT2026-12-25 10:02:46.19\tT\tn\t0\t12us\tnull\t\n");
    let tree = decode_payload(&payload).unwrap();
    assert_eq!(tree.messages.len(), 2);
    assert_eq!((tree.messages[0].duration_us, tree.messages[0].data.as_ref()), (12, ""));
    assert_eq!((tree.messages[1].depth, tree.messages[1].data.as_ref()), (1, "a\t\nEb\t\n"));
}

#[test]
fn pt1_uses_one_zone_for_the_whole_tree() {
    let payload = pt1("t2026-12-25 10:01:46.00\tT\tn\t\nT2026-12-25 10:02:46.00\tT\tn\t0\t60000000us\t\t\n");
    assert_eq!(decode_payload(&payload).unwrap().messages[0].timestamp_ms, RECEIVED_MS - 60_000);
}

/// 固定接收时刻，不依赖跑测试时的钟点。上海 17:42 时，旧规则会把 10:02 当成 UTC。
#[test]
fn pt1_naive_time_uses_the_configured_zone_after_shanghai_afternoon() {
    let received = 1_798_191_720_000; // 2026-12-25 17:42 Asia/Shanghai
    let payload = pt1("E2026-12-25 10:02:46.18\tt\tn\t0\t\t\n");
    let shanghai = decode(&payload, Shanghai).unwrap().messages[0].timestamp_ms;
    let as_utc = decode(&payload, chrono_tz::UTC).unwrap().messages[0].timestamp_ms;
    assert_eq!(shanghai, 1_798_164_166_180);
    assert_eq!(as_utc, 1_798_192_966_180);
    assert!((as_utc - received).abs() < (shanghai - received).abs());
    assert!(as_utc - received > 10 * 60 * 1000);

    // NT1 时间是 epoch 毫秒，换 PT1 时区参数也不变。
    let nt1 = &frame("java-sql-root")[4..];
    assert_eq!(decode(nt1, Shanghai).unwrap().messages[0].timestamp_ms, 1_798_164_158_398);
    assert_eq!(decode(nt1, chrono_tz::UTC).unwrap().messages[0].timestamp_ms, 1_798_164_158_398);
}

#[test]
fn pt1_rejects_malformed_frames() {
    let start = "t2026-12-25 10:02:46.18\tT\tn\t\n";
    for (records, error) in [
        (start.to_owned(), DecodeError::Unbalanced),
        ("T2026-12-25 10:02:46.18\tT\tn\t0\t1us\t\t\n".to_owned(), DecodeError::Unbalanced),
        ("Z2026-12-25 10:02:46.18\tT\tn\t0\t\t\n".to_owned(), DecodeError::Record(b'Z')),
        ("A2026-12-25 10:02:46.18\tT\tn\t0\tus\t\t\n".to_owned(), DecodeError::Text("us".into())),
        (start.repeat(MAX_DEPTH + 1), DecodeError::TooDeep),
    ] {
        assert_eq!(decode_payload(&pt1(&records)).unwrap_err(), error);
    }
}

#[test]
fn pt1_extreme_dates_never_panic() {
    for date in ["+262142-12-31 23:59:59.999", "-262143-01-01 00:00:00.0", "0000-01-01 00:00:00.0", "2026-12-25 23:59:60.9"] {
        for zone in [Shanghai, chrono_tz::America::New_York] {
            let _ = decode(&pt1(&format!("E{date}\tt\tn\t0\t\t\n")), zone);
        }
    }
}

#[test]
fn helpers() {
    assert_eq!(normalize_url("/order/12345/pay"), "/order/{num}/pay");
    assert_eq!(normalize_url("/a/1/2.3/"), "/a/{num}/{num}/");
    assert_eq!(normalize_url("/a/1x/b"), "/a/1x/b");
    assert_eq!(MessageId::parse("a-b-ac1e0002.77-499490-3"), Some(MessageId { domain: "a-b", ip_hex: "ac1e0002.77", hour: 499490, index: 3 }));
    assert_eq!(MessageId::parse("x-1"), None);
    assert_eq!(parse_batch(Kind::Transaction, "@900;10;3;1,900"), Some(Batch { count: 900, fail: 10, sum_ms: 3, durations: vec![(1, 900)] }));
    assert_eq!(parse_batch(Kind::Transaction, "@200;0;0;1,200;").unwrap().count, 200);
    assert_eq!(parse_batch(Kind::Event, "@57;3").unwrap().fail, 3);
    assert_eq!(parse_batch(Kind::Event, "@bob;3"), None);
    for (d, b) in [(0, 1), (19, 19), (23, 20), (219, 200), (1115, 1100), (3500, 3500), (45_000, 40_000), (1_000_000, 1_048_576), (3_600_001, 3_600_000)] {
        assert_eq!(duration_bucket(d), b);
    }
}
