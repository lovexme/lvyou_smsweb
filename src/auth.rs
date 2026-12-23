//! 口令哈希、会话 token、CSRF 派生、cookie 拼装。
//!
//! 与原版对齐：cookie 名 board_mgr_auth（httpOnly）/ board_mgr_csrf
//! （JS 可读）、CSRF 头 X-CSRF-Token、TTL 默认 2h、Bearer 豁免 CSRF。
//! 刻意偏离（P0/P1 修复）：
//! - 口令以 argon2id 哈希存 DB settings，不再明文 env 比对（原版明文
//!   compare_digest）；改密写新哈希 + 吊销全部会话 + 轮换 CSRF 密钥，
//!   重启后仍生效（原版 lvyou pass 只改 conf 不生效）。
//! - 会话 token 只存 SHA-256 哈希（原版明文落库）。
//! - CSRF 密钥为 DB 中随机密钥（原版由明文口令派生）；改密即轮换，
//!   旧 CSRF cookie 随会话吊销一并失效。

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use hmac::{Hmac, Mac};
use rand_core::OsRng;
use sha2::{Digest, Sha256};
use std::io::Read;
use subtle::ConstantTimeEq;

pub const SETTING_PASSWORD_HASH: &str = "ui_password_hash";
pub const SETTING_CSRF_SECRET: &str = "csrf_secret";

pub fn hash_password(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("口令哈希失败: {e}"))
}

pub fn verify_password(password: &str, stored_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// 常量时间字符串比较（用户名等非哈希字段）。
pub fn ct_eq(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

fn random_hex(bytes: usize) -> Result<String, String> {
    let mut buf = vec![0u8; bytes];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .map_err(|e| format!("读取 /dev/urandom 失败: {e}"))?;
    Ok(hex_encode(&buf))
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// 会话 token：32 字节随机 hex（原版 token_urlsafe(32)；格式不同但
/// 对前端不透明，cookie 语义一致）。
pub fn new_token() -> Result<String, String> {
    random_hex(32)
}

pub fn new_secret() -> Result<String, String> {
    random_hex(32)
}

pub fn token_hash(token: &str) -> String {
    hex_encode(&Sha256::digest(token.as_bytes()))
}

/// Non-authorizing session identifier used to bind browser logout retries.
/// Keep the hash domain separate from the database token hash.
pub fn session_generation(token: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"lvyou-ui-session-v1:");
    hash.update(token.as_bytes());
    hex_encode(&hash.finalize())
}

/// CSRF 双提交值：HMAC-SHA256(csrf_secret, token) hex。
pub fn csrf_for_token(csrf_secret: &str, token: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(csrf_secret.as_bytes())
        .expect("HMAC accepts any key length");
    mac.update(token.as_bytes());
    hex_encode(&mac.finalize().into_bytes())
}

pub fn csrf_matches(csrf_secret: &str, token: &str, provided: &str) -> bool {
    if provided.is_empty() {
        return false;
    }
    ct_eq(&csrf_for_token(csrf_secret, token), provided)
}

fn samesite_attr(v: &str) -> &'static str {
    match v {
        "strict" => "Strict",
        "none" => "None",
        _ => "Lax",
    }
}

pub fn auth_cookie(name: &str, token: &str, ttl: i64, secure: bool, samesite: &str) -> String {
    format!(
        "{name}={token}; Max-Age={ttl}; Path=/; HttpOnly; SameSite={}{}",
        samesite_attr(samesite),
        if secure { "; Secure" } else { "" }
    )
}

pub fn csrf_cookie(name: &str, csrf: &str, ttl: i64, secure: bool, samesite: &str) -> String {
    format!(
        "{name}={csrf}; Max-Age={ttl}; Path=/; SameSite={}{}",
        samesite_attr(samesite),
        if secure { "; Secure" } else { "" }
    )
}

pub fn clear_cookie(name: &str) -> String {
    format!("{name}=; Max-Age=0; Path=/")
}

/// 从 Cookie 头取指定 cookie 值（字面解析，不做 URL 解码：本系统
/// token/csrf 均为 hex，无需编码）。
pub fn cookie_value(cookie_header: Option<&str>, name: &str) -> Option<String> {
    let header = cookie_header?;
    for part in header.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            if k.trim() == name {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}
