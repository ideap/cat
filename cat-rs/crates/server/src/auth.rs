//! 可选的登录与角色权限。设置 `CAT_ADMIN_PASSWORD` 后启用。沿用原版的数值角色：用户级别不低于资源要求的级别即可访问。
use std::collections::BTreeMap;
use std::time::Duration;

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::config::Settings;
use crate::time::now_ms;

pub const COOKIE: &str = "cat_session";
pub const TTL_SECONDS: i64 = 8 * 3600;
pub const SUPER: u32 = 100;
const ROUNDS: u32 = 100_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Access {
    pub users: Vec<User>,
    /// 角色名 -> 级别。
    pub roles: BTreeMap<String, u32>,
    /// 权限码（可用 `report:*`、`*:update` 通配）-> 所需级别，覆盖默认值。
    pub resources: BTreeMap<String, u32>,
}

impl Default for Access {
    fn default() -> Self {
        Self { users: Vec::new(), roles: BTreeMap::from([("viewer".into(), 1), ("operator".into(), 10), ("admin".into(), 50)]), resources: BTreeMap::new() }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct User {
    pub name: String,
    pub role: u32,
    /// 入库的 PBKDF2 结果；为空表示只能用 LDAP 登录。不会返回给调用者。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hash: String,
    /// 只在保存时提交，用来设置或重置密码。
    #[serde(skip_serializing)]
    pub password: String,
}

fn mac(secret: &str, text: &str) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac accepts any key");
    mac.update(b"cat-session:");
    mac.update(text.as_bytes());
    mac
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    (0..text.len()).step_by(2).map(|i| text.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect()
}

/// PBKDF2-HMAC-SHA256，输出 32 字节。
fn pbkdf2(password: &str, salt: &[u8], rounds: u32) -> [u8; 32] {
    let base = Hmac::<Sha256>::new_from_slice(password.as_bytes()).expect("hmac accepts any key");
    let mut first = base.clone();
    first.update(salt);
    first.update(&1u32.to_be_bytes());
    let mut block: [u8; 32] = first.finalize().into_bytes().into();
    let mut out = block;
    for _ in 1..rounds {
        let mut m = base.clone();
        m.update(&block);
        block = m.finalize().into_bytes().into();
        out.iter_mut().zip(block).for_each(|(o, b)| *o ^= b);
    }
    out
}

fn same(a: &[u8], b: &[u8]) -> bool {
    let expected = mac("cmp", &hex(a)).finalize().into_bytes();
    mac("cmp", &hex(b)).verify_slice(&expected).is_ok()
}

pub fn hash_password(password: &str) -> String {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).expect("os random source");
    format!("pbkdf2${ROUNDS}${}${}", hex(&salt), hex(&pbkdf2(password, &salt, ROUNDS)))
}

fn verify_password(stored: &str, password: &str) -> bool {
    let parts: Vec<&str> = stored.split('$').collect();
    let ["pbkdf2", rounds, salt, hash] = parts[..] else { return false };
    match (rounds.parse::<u32>(), unhex(salt), unhex(hash)) {
        (Ok(rounds), Some(salt), Some(hash)) if rounds <= 10 * ROUNDS => same(&pbkdf2(password, &salt, rounds), &hash),
        _ => false,
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 100 && name.chars().all(|c| c.is_alphanumeric() || "-_.@".contains(c))
}

impl Access {
    /// 校验并整理提交的配置：设置新密码，沿用未修改用户的旧密码。
    pub fn prepared(mut self, old: &Access, admin: &str, known: impl Fn(&str) -> bool) -> Result<Self, String> {
        for i in 0..self.users.len() {
            let u = &self.users[i];
            if !valid_name(&u.name) || u.name == admin || self.users[..i].iter().any(|o| o.name == u.name) {
                return Err(format!("用户名无效或重复: {}", u.name));
            }
            let u = &mut self.users[i];
            let password = std::mem::take(&mut u.password);
            u.hash = if password.is_empty() {
                old.users.iter().find(|o| o.name == u.name).map(|o| o.hash.clone()).unwrap_or_default()
            } else if password.chars().count() < 8 {
                return Err(format!("{} 的密码至少 8 个字符", u.name));
            } else {
                hash_password(&password)
            };
        }
        if self.users.iter().map(|u| u.role).chain(self.roles.values().copied()).chain(self.resources.values().copied()).any(|r| r > SUPER) {
            return Err(format!("角色级别不能超过 {SUPER}"));
        }
        if let Some(code) = self.resources.keys().find(|c| !known(c)) {
            return Err(format!("权限码不存在: {code}"));
        }
        Ok(self)
    }

    pub fn public(&self) -> Self {
        let mut copy = self.clone();
        copy.users.iter_mut().for_each(|u| u.hash.clear());
        copy
    }

    /// 访问某个权限码需要的级别。精确匹配优先，其次是通配。
    pub fn required(&self, permission: &str) -> u32 {
        if fixed_open(permission) {
            return 0;
        }
        if let Some(level) = self.resources.get(permission) {
            return *level;
        }
        let wildcard = self.resources.iter().filter(|(p, _)| covers(p, permission)).map(|(_, l)| *l).max();
        wildcard.unwrap_or_else(|| default_level(permission))
    }
}

/// 会话、客户端路由、健康检查和节点间接口不受角色配置影响。
fn fixed_open(permission: &str) -> bool {
    ["auth:session:", "router:", "system:health:", "cluster:peer:"].iter().any(|p| permission.starts_with(p))
}

/// 未单独配置时的级别：报表公开，告警给运维，系统配置和用户管理给管理员。
fn default_level(permission: &str) -> u32 {
    match permission {
        "auth:access:query" | "auth:access:update" => 50,
        "config:runtime:update" | "config:ops:update" | "report:history:update" | "system:ops:update" | "system:ops:query" => 50,
        "alert:rule:query" => 10,
        p if p.ends_with(":update") => 10,
        _ => 0,
    }
}

pub fn covers(pattern: &str, permission: &str) -> bool {
    let (a, b): (Vec<_>, Vec<_>) = (pattern.split(':').collect(), permission.split(':').collect());
    (a.len() == b.len() || (a.len() < b.len() && a.last() == Some(&"*") && a.len() == 2)) && a.iter().zip(&b).all(|(x, y)| *x == "*" || x == y)
}

async fn ldap_login(url: &str, template: &str, user: &str, password: &str) -> bool {
    // 空密码在 LDAP 里是匿名绑定，会成功。
    if password.is_empty() || !valid_name(user) {
        return false;
    }
    let dn = template.replace("{0}", &ldap3::dn_escape(user));
    let attempt = async {
        let (conn, mut ldap) = ldap3::LdapConnAsync::new(url).await?;
        ldap3::drive!(conn);
        let ok = ldap.simple_bind(&dn, password).await.map(|r| r.rc == 0);
        let _ = ldap.unbind().await;
        ok
    };
    match tokio::time::timeout(Duration::from_secs(5), attempt).await {
        Ok(Ok(ok)) => ok,
        Ok(Err(error)) => {
            tracing::warn!("LDAP 登录失败: {error}");
            false
        }
        Err(_) => false,
    }
}

/// 用户已删除后，他的会话立即失效。密码变化也会让旧会话失效。
fn stamp(settings: &Settings, access: &Access, user: &str) -> Option<(u32, String)> {
    let (admin, _) = settings.admin.as_ref()?;
    if user == admin {
        return Some((SUPER, String::new()));
    }
    match access.users.iter().find(|u| u.name == user) {
        Some(u) => Some((u.role, u.hash.clone())),
        None => settings.ldap.as_ref().map(|(_, _, role)| (*role, String::new())),
    }
}

/// 会话由签名保证，集群各节点配置相同密码即可互认。
pub async fn issue(settings: &Settings, access: &Access, user: &str, password: &str) -> Option<String> {
    let (admin, secret) = settings.admin.as_ref()?;
    let ok = if user == admin {
        same(password.as_bytes(), secret.as_bytes())
    } else if let Some(u) = access.users.iter().find(|u| u.name == user && !u.hash.is_empty()) {
        let (hash, password) = (u.hash.clone(), password.to_owned());
        tokio::task::spawn_blocking(move || verify_password(&hash, &password)).await.unwrap_or(false)
    } else if let Some((url, template, _)) = &settings.ldap {
        ldap_login(url, template, user, password).await
    } else {
        false
    };
    if !ok {
        return None;
    }
    let (_, stamp) = stamp(settings, access, user)?;
    let expires = now_ms() / 1000 + TTL_SECONDS;
    Some(format!("{expires}.{}.{}", hex(user.as_bytes()), hex(&mac(secret, &format!("{user}.{expires}.{stamp}")).finalize().into_bytes())))
}

/// 已登录的 `(用户, 级别)`。
pub fn session(settings: &Settings, access: &Access, cookie: Option<&str>) -> Option<(String, u32)> {
    let (_, secret) = settings.admin.as_ref()?;
    let token = cookie?.split(';').find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))?;
    let mut parts = token.split('.');
    let (expires, user, signature) = (parts.next()?, String::from_utf8(unhex(parts.next()?)?).ok()?, unhex(parts.next()?)?);
    let (role, stamp) = stamp(settings, access, &user)?;
    let valid = mac(secret, &format!("{user}.{expires}.{stamp}")).verify_slice(&signature).is_ok() && expires.parse::<i64>().is_ok_and(|e| e > now_ms() / 1000);
    valid.then_some((user, role))
}

/// 节点间接口的凭据。未启用登录时不需要。
pub fn peer_token(settings: &Settings) -> String {
    settings.admin.as_ref().map(|(_, secret)| hex(&mac(secret, "cluster-peer").finalize().into_bytes())).unwrap_or_default()
}

pub fn is_peer(settings: &Settings, token: &str) -> bool {
    match &settings.admin {
        None => true,
        Some((_, secret)) => unhex(token).is_some_and(|raw| mac(secret, "cluster-peer").verify_slice(&raw).is_ok()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hashing_and_levels() {
        assert_eq!(hex(&pbkdf2("password", b"salt", 2)), "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43");
        let h = hash_password("12345678");
        assert!(verify_password(&h, "12345678") && !verify_password(&h, "12345679"));
        let mut a = Access::default();
        assert_eq!((a.required("report:top:query"), a.required("alert:rule:update"), a.required("config:ops:update")), (0, 10, 50));
        a.resources.insert("report:*".into(), 1);
        a.resources.insert("report:top:query".into(), 0);
        a.resources.insert("*:*:*".into(), 5);
        assert_eq!((a.required("report:top:query"), a.required("logview:trace:query"), a.required("auth:session:create")), (0, 5, 0));
    }
}
