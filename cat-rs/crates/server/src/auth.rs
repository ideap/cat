//! 可选的管理员登录。设置 `CAT_ADMIN_PASSWORD` 后，修改类接口和告警配置需要登录。
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::config::Settings;
use crate::time::now_ms;

pub const COOKIE: &str = "cat_session";
pub const TTL_SECONDS: i64 = 8 * 3600;

fn mac(secret: &str, text: &str) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac accepts any key");
    mac.update(b"cat-session:");
    mac.update(text.as_bytes());
    mac
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 会话由签名保证，集群各节点配置相同密码即可互认。
pub fn issue(settings: &Settings, user: &str, password: &str) -> Option<String> {
    let (admin, secret) = settings.admin.as_ref()?;
    let expected = mac(secret, secret).finalize().into_bytes();
    let ok = mac(password, password).verify_slice(&expected).is_ok() && user == admin;
    let expires = (now_ms() / 1000 + TTL_SECONDS).to_string();
    ok.then(|| format!("{expires}.{}", hex(&mac(secret, &format!("{admin}.{expires}")).finalize().into_bytes())))
}

pub fn allowed(settings: &Settings, cookie: Option<&str>) -> bool {
    let Some((admin, secret)) = &settings.admin else { return true };
    let token = cookie.unwrap_or_default().split(';').find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='));
    let Some((expires, signature)) = token.and_then(|t| t.split_once('.')) else { return false };
    let raw: Option<Vec<u8>> = (0..signature.len()).step_by(2).map(|i| signature.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
    raw.is_some_and(|raw| mac(secret, &format!("{admin}.{expires}")).verify_slice(&raw).is_ok()) && expires.parse::<i64>().is_ok_and(|e| e > now_ms() / 1000)
}
