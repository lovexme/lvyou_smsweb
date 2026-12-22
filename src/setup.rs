//! 仅全新空库允许免码初始化，亦支持内网直连或一次性设置码。旧库缺失密码仍拒绝启动。
//! 在 SQLite 写事务内核销设置码、保存密码和建立会话，避免并发覆盖或半完成。
use crate::{
    auth,
    config::{is_placeholder_secret, Config},
    db::{now_ts, Db},
    error::{ApiError, ApiResult},
    network, platform, routes, AppState,
};
use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    Json,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    net::{IpAddr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{atomic::Ordering, Arc},
};

pub(crate) const KEY: &str = "lvyou_setup_code_hash";
pub(crate) const LAN: &str = "pending-lan";
pub(crate) const OPEN: &str = "pending-open";

pub(crate) fn needs_code(config: &Config) -> bool {
    config.ui_pass.is_empty() && !config.insecure_default_password
}

/// 在建表前和签发设置码前都检查，兼容初次建表中途断电的情况。
pub(crate) fn pending(conn: &Connection) -> rusqlite::Result<bool> {
    let has_table = |name: &str| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [name],
            |r| r.get::<_, bool>(0),
        )
    };
    if !has_table("settings")? {
        return Ok(false);
    }
    let marked: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM settings WHERE key=?1 AND (value='pending' OR value='pending-lan' OR value='pending-open' OR length(value)=64))
          AND NOT EXISTS(SELECT 1 FROM settings WHERE key=?2)",
        [KEY, auth::SETTING_PASSWORD_HASH],
        |r| r.get(0),
    )?;
    if !marked {
        return Ok(false);
    }
    if has_table("devices")? {
        conn.query_row("SELECT NOT EXISTS(SELECT 1 FROM devices)", [], |r| r.get(0))
    } else {
        conn.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table'
             AND name NOT IN ('settings','sessions') AND name NOT LIKE 'sqlite_%')",
            [],
            |r| r.get(0),
        )
    }
}

fn code_path(db: &Path) -> PathBuf {
    let mut path = db.as_os_str().to_owned();
    path.push(".setup-code");
    PathBuf::from(path)
}

fn issue_code(db: &Path) -> Result<String, String> {
    let path = code_path(db);
    let code = &auth::new_secret()?[..32];
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", auth::new_token()?));
    let tmp = PathBuf::from(tmp);
    let error = |e| {
        format!(
            "无法写入设置码文件 {}，请检查数据卷权限: {e}",
            path.display()
        )
    };
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp).map_err(error)?;
    if let Err(e) = writeln!(file, "{code}")
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&tmp, &path))
    {
        let _ = fs::remove_file(&tmp);
        return Err(error(e));
    }
    Ok(auth::token_hash(code))
}

fn remove_code(db: &Path) {
    if let Err(e) = fs::remove_file(code_path(db)) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("设置码已失效，清理设置码文件失败，请手动删除: {e}");
        }
    }
}

pub(crate) fn credentials(config: &Config, db: &Db) -> Result<(String, String), String> {
    let mut conn = db.lock_conn();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let read = |key: &str| {
        tx.query_row("SELECT value FROM settings WHERE key=?1", [key], |r| {
            r.get::<_, String>(0)
        })
        .optional()
        .map_err(|e| e.to_string())
    };
    let save = |key: &str, value: &str| {
        tx.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)",
            [key, value],
        )
        .map_err(|e| e.to_string())
    };
    let pending = pending(&tx).map_err(|e| e.to_string())?;
    let marker = read(KEY)?;
    // A missing/blank configuration must never widen a protected pending setup.
    // Only a deliberate local operator configuration can change an unused LAN
    // marker to the open policy. Issued codes and established credentials stay protected.
    let switch_lan = pending && !config.require_existing_db && needs_code(config)
        && config.setup_explicit_open && !config.setup_code_required
        && !config.setup_lan_only && marker.as_deref() == Some(LAN);
    let lan = pending && !config.setup_code_required && !switch_lan
        && (marker.as_deref() == Some(LAN)
            || (config.setup_lan_only && marker.as_deref() == Some(OPEN)));
    let open = pending && !config.setup_code_required && !config.setup_lan_only
        && (marker.as_deref() == Some(OPEN) || switch_lan);
    let hash = match read(auth::SETTING_PASSWORD_HASH)? {
        Some(h) if !h.is_empty() => h,
        None if pending && needs_code(config) && !config.require_existing_db => {
            if lan {
                save(KEY, LAN)?;
            } else if switch_lan {
                save(KEY, OPEN)?;
            } else if !open {
                save(KEY, &issue_code(&config.db_path)?)?;
            }
            String::new()
        }
        _ => {
            config
                .validate_initial_password()
                .map_err(|e| e.to_string())?;
            let initial = if config.ui_pass.is_empty() {
                "admin"
            } else {
                &config.ui_pass
            };
            let hash = auth::hash_password(initial)?;
            save(auth::SETTING_PASSWORD_HASH, &hash)?;
            hash
        }
    };
    let secret = match read(auth::SETTING_CSRF_SECRET)? {
        Some(s) if !s.is_empty() => s,
        _ => {
            let s = auth::new_secret()?;
            save(auth::SETTING_CSRF_SECRET, &s)?;
            s
        }
    };
    if pending {
        tx.execute("DELETE FROM sessions", [])
            .map_err(|e| e.to_string())?;
        if !hash.is_empty() {
            tx.execute("DELETE FROM settings WHERE key=?1", [KEY])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    if hash.is_empty() && open {
        eprintln!("首次启动：请打开管理台设置管理员密码。设置完成前，任何能访问该面板的人均可先完成初始化；请立即设置，勿分享未初始化地址。");
        remove_code(&config.db_path);
    } else if hash.is_empty() && lan {
        eprintln!("首次启动：请在可信内网直接访问 NAS 内网 IP 和监听端口完成设置。初始化前不要公开映射面板。");
        remove_code(&config.db_path);
    } else if hash.is_empty() {
        eprintln!("首次启动：请从数据卷读取 {} 中的一次性设置码，到控制台设置管理员密码。未完成前重启会更换设置码。", code_path(&config.db_path).display());
    } else {
        // A process can stop after the password transaction commits but
        // before finish() removes the sidecar. Remove only the fixed app-owned
        // path (not its contents or a symlink target); failure is non-fatal.
        remove_code(&config.db_path);
    }
    Ok((hash, secret))
}

pub(crate) async fn status(State(state): State<Arc<AppState>>) -> Json<Value> {
    let required = state.setup_required.load(Ordering::Acquire);
    // Report only the effective public policy, never the marker/hash or credential.
    // An unavailable or unrecognized marker must not appear code-less.
    let marker = if required { state.db.get_setting(KEY).ok().flatten() } else { None };
    let mode = match marker.as_deref() {
        Some(OPEN) => Some("open"),
        Some(LAN) => Some("lan"),
        Some(hash) if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) => Some("code"),
        _ => None,
    };
    let code_required = required && !matches!(mode, Some("lan" | "open"));
    Json(json!({"ok":true,"required":required,"code_required":code_required,"mode":mode,"version":routes::VERSION}))
}

fn finished() -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "初始化已完成，请直接登录")
}

fn unavailable<T>(_: T) -> ApiError {
    ApiError::internal("无法完成初始化，请检查数据目录权限和可用空间后重试")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Inspect {
    #[serde(default)]
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Complete {
    #[serde(default)]
    code: String,
    password: String,
}

// LAN mode is only for a newly allocated empty DB, never for resetting an
// established administrator. Direct source and literal local Host are required;
// forwarded addresses are not trusted. This is not a substitute for isolating
// the installation network: another directly connected LAN user can still win.
fn local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_private() || v.is_loopback() || v.is_link_local(),
        IpAddr::V6(v) => v.to_ipv4_mapped().map(|v| local_ip(IpAddr::V4(v))).unwrap_or_else(|| {
            v.is_loopback() || v.is_unique_local() || v.is_unicast_link_local()
        }),
    }
}

// A globally routable IPv6 address can still be on the local LAN. Do not
// equate GUA with WAN, but require evidence of a shared, directly routed
// prefix on the actual interface holding the requested address. Linux Docker
// Host sees the NAS interface; an unrelated egress/default route never counts.
fn global_v6(v: Ipv6Addr) -> bool {
    v.segments()[0] & 0xe000 == 0x2000
}

fn same_v6_prefix(a: u128, b: u128, len: u32) -> bool {
    (64..=128).contains(&len) && (a >> (128 - len)) == (b >> (128 - len))
}

fn proc_hex_ip(value: &str) -> Option<u128> {
    (value.len() == 32).then(|| u128::from_str_radix(value, 16).ok()).flatten()
}

fn on_link_global_v6(peer: Ipv6Addr, host: Ipv6Addr, addresses: &str, routes: &str) -> bool {
    if !global_v6(peer) || !global_v6(host) || peer == host { return false; }
    let peer = u128::from(peer);
    let host = u128::from(host);
    addresses.lines().any(|line| {
        let v: Vec<&str> = line.split_whitespace().collect();
        if v.len() != 6 || proc_hex_ip(v[0]) != Some(host) || v[3] != "00" { return false; }
        let (Ok(prefix), Ok(flags)) = (u32::from_str_radix(v[2], 16), u32::from_str_radix(v[4], 16)) else { return false; };
        // Tentative or DAD-failed addresses are not evidence of local access.
        // DHCPv6 may assign /128 while RA installs an explicit on-link /64.
        // In that case the connected route below must cover both IPs.
        if flags & (0x40 | 0x08) != 0 || (prefix != 128 && !same_v6_prefix(peer, host, prefix)) { return false; }
        routes.lines().any(|line| {
            let r: Vec<&str> = line.split_whitespace().collect();
            if r.len() != 10 || r[9] != v[5] || proc_hex_ip(r[4]) != Some(0) { return false; }
            let (Some(target), Ok(len), Some(source), Ok(source_len), Ok(flags)) = (
                proc_hex_ip(r[0]), u32::from_str_radix(r[1], 16), proc_hex_ip(r[2]),
                u32::from_str_radix(r[3], 16), u32::from_str_radix(r[8], 16)
            ) else { return false; };
            // Only a directly connected, up, non-reject route. No default
            // route, gateway, or source-specific route is used as evidence.
            let direct = flags & 1 != 0 && flags & (0x2 | 0x200) == 0 && source == 0 && source_len == 0
                && (prefix == 128 || len >= prefix) && len < 128
                && same_v6_prefix(target, peer, len) && same_v6_prefix(target, host, len);
            // A conflicting, equally/more-specific route is not trustworthy
            // on-link evidence, even if a broader connected route also exists.
            direct && !routes.lines().any(|other| {
                let t: Vec<&str> = other.split_whitespace().collect();
                if t.len() != 10 { return false; }
                let (Some(dst), Ok(bits), Some(gateway), Ok(f)) = (
                    proc_hex_ip(t[0]), u32::from_str_radix(t[1], 16), proc_hex_ip(t[4]), u32::from_str_radix(t[8], 16)
                ) else { return false; };
                bits >= len && same_v6_prefix(dst, peer, bits)
                    && (f & (1 | 0x200) != 0)
                    && (gateway != 0 || f & (0x2 | 0x200) != 0 || t[9] != v[5])
            })
        })
    })
}

fn current_on_link_v6(peer: Ipv6Addr, host: Ipv6Addr) -> bool {
    // Fail closed on non-Linux, absent procfs, or insufficient network evidence.
    if !global_v6(peer) || !global_v6(host) { return false; }
    match (fs::read_to_string("/proc/net/if_inet6"), fs::read_to_string("/proc/net/ipv6_route")) {
        (Ok(a), Ok(r)) => on_link_global_v6(peer, host, &a, &r),
        _ => false,
    }
}

fn direct_lan_setup_with(
    addr: SocketAddr, local: Option<SocketAddr>, headers: &HeaderMap,
    on_link: impl FnOnce(Ipv6Addr, Ipv6Addr) -> bool,
) -> bool {
    if headers.keys().any(|k| {
        let n = k.as_str();
        n == "forwarded" || n.starts_with("x-forwarded-") || n == "x-real-ip"
            || n == "cf-connecting-ip" || n == "true-client-ip"
    }) {
        return false;
    }
    let mut hosts = headers.get_all("host").iter();
    let Some(host) = hosts.next().and_then(|v| v.to_str().ok()) else { return false; };
    if hosts.next().is_some() { return false; }
    let Ok(authority) = host.parse::<axum::http::uri::Authority>() else { return false; };
    if authority.port().is_some() && authority.port_u16().is_none() { return false; }
    let name = authority.host().trim_start_matches('[').trim_end_matches(']');
    // A cross-origin browser cannot create a fresh admin behind the user's back.
    // Origin is automatically supplied on a browser JSON POST; CLI callers must
    // provide it explicitly. Refuse missing/null and malformed/parallel values.
    let mut origins = headers.get_all("origin").iter();
    let Some(origin) = origins.next().and_then(|v| v.to_str().ok()) else { return false; };
    if origins.next().is_some() || origin != format!("http://{host}") { return false; }
    if name.eq_ignore_ascii_case("localhost") { return addr.ip().is_loopback(); }
    let Ok(host_ip) = name.parse::<IpAddr>() else { return false; };
    if local_ip(addr.ip()) && local_ip(host_ip) { return true; }
    match (addr.ip(), host_ip) {
        (IpAddr::V6(peer), IpAddr::V6(host)) => {
            local.is_some_and(|dest| dest.ip() == IpAddr::V6(host) && dest.port() == authority.port_u16().unwrap_or(80)) && on_link(peer, host)
        },
        _ => false,
    }
}

fn direct_lan_setup(addr: SocketAddr, local: Option<SocketAddr>, headers: &HeaderMap) -> bool {
    direct_lan_setup_with(addr, local, headers, current_on_link_v6)
}

// A first-run claim is deliberately available to whoever reaches an empty,
// uninitialized instance. This guard prevents cross-site browser submissions;
// it is not identity proof. HTTP/HTTPS reverse proxies may rewrite Host.
fn open_setup_origin(headers: &HeaderMap) -> bool {
    let single = |name: &'static str| -> Option<&str> {
        let mut values = headers.get_all(name).iter();
        let value = values.next()?.to_str().ok()?;
        if values.next().is_some() { return None; }
        Some(value)
    };
    // Cross-site browsers cannot set or forge Fetch Metadata. Some browsers
    // omit Origin for a same-origin JSON POST, so explicit same-origin metadata
    // alone is valid when Origin is absent (never when malformed/duplicated).
    let same_origin = if headers.contains_key("sec-fetch-site") {
        if single("sec-fetch-site") != Some("same-origin") { return false; }
        true
    } else { false };
    let explicit_origin = headers.contains_key("origin");
    let source = if explicit_origin {
        let Some(origin) = single("origin") else { return false; };
        origin
    } else {
        if same_origin { return true; }
        // Non-secure HTTP browsers may omit Fetch Metadata and Origin. A
        // single Referer can still establish the page's public authority.
        let Some(referer) = single("referer") else { return false; };
        referer
    };
    let Ok(uri) = source.parse::<axum::http::Uri>() else { return false; };
    let (Some(scheme), Some(authority)) = (uri.scheme_str(), uri.authority()) else { return false; };
    if !matches!(scheme, "http" | "https") || authority.as_str().contains('@')
        || authority.host().is_empty() || (explicit_origin && source != format!("{scheme}://{authority}")) {
        return false;
    }
    // Fetch Metadata is browser-controlled; a modern browser performing the
    // same-origin JSON request remains same-origin even when upstream Host is
    // rewritten. Reject explicitly cross-origin metadata, including same-site.
    if same_origin { return true; }
    // Older clients: require the public authority to be preserved or forwarded.
    // Forwarding fields are NOT used to establish client identity or trust.
    let matches_authority = |h: &str| h.parse::<axum::http::uri::Authority>().ok()
        .is_some_and(|host| host.as_str().eq_ignore_ascii_case(authority.as_str()));
    if ["host", "x-forwarded-host"].iter().any(|&name| single(name).is_some_and(matches_authority)) {
        return true;
    }
    // Support the standardized single-hop Forwarded host parameter. Reject
    // chains/ambiguous hosts rather than guessing which public authority wins.
    let Some(forwarded) = single("forwarded").filter(|v| !v.contains(',')) else { return false; };
    let mut hosts = forwarded.split(';').filter_map(|entry| {
        let (name, value) = entry.trim().split_once('=')?;
        name.trim().eq_ignore_ascii_case("host").then_some(value.trim())
    });
    let Some(host) = hosts.next() else { return false; };
    if hosts.next().is_some() { return false; }
    let host = host.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(host);
    matches_authority(host)
}

fn verify(state: &AppState, addr: SocketAddr, local: Option<SocketAddr>, headers: &HeaderMap, code: &str) -> ApiResult<String> {
    if !state.setup_required.load(Ordering::Acquire) {
        return Err(finished());
    }
    let ip = addr.ip().to_string();
    if !platform::rate_check_and_add(state, "setup_ip", &ip, 5, 60).map_err(unavailable)? {
        return Err(ApiError::too_many_requests(
            "首次设置尝试过于频繁，请稍后重试",
        ));
    }
    let expected = state
        .db
        .get_setting(KEY)
        .map_err(unavailable)?
        .ok_or_else(finished)?;
    if expected == OPEN {
        if !open_setup_origin(headers) {
            return Err(ApiError::forbidden("首次设置请求来源异常，请直接打开管理台页面后重新设置。"));
        }
        let _ = platform::rate_release_one(state, "setup_ip", &ip);
        return Ok(OPEN.to_owned());
    }
    if expected == LAN {
        if !direct_lan_setup(addr, local, headers) {
            return Err(ApiError::forbidden("当前为内网保护首设模式，请从可信内网直接打开管理台完成首次设置（不经反代）。"));
        }
        let _ = platform::rate_release_one(state, "setup_ip", &ip);
        return Ok(LAN.to_owned());
    }
    let digest = auth::token_hash(code.trim());
    if !auth::ct_eq(&expected, &digest) {
        return Err(ApiError::forbidden(
            "设置码不正确或已失效，请读取数据卷中最新的设置码",
        ));
    }
    let _ = platform::rate_release_one(state, "setup_ip", &ip);
    Ok(digest)
}

// 不直接回显反序列化错误，避免原始请求中的密码或设置码出现在响应里。
fn invalid_body(error: JsonRejection) -> ApiError {
    match error.status() {
        StatusCode::PAYLOAD_TOO_LARGE => ApiError::new(error.status(), "设置请求不能超过 16 KiB"),
        StatusCode::UNSUPPORTED_MEDIA_TYPE => {
            ApiError::new(error.status(), "请使用 application/json")
        }
        _ => ApiError::bad_request("设置请求格式错误，请检查提交字段"),
    }
}

pub(crate) async fn inspect(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    endpoints: Option<axum::Extension<ConnectInfo<crate::ConnectionEndpoints>>>,
    headers: HeaderMap,
    payload: Result<Json<Inspect>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    let Json(input) = payload.map_err(invalid_body)?;
    let local = endpoints.and_then(|axum::Extension(ConnectInfo(info))| info.local);
    verify(&state, addr, local, &headers, &input.code)?;
    tokio::task::spawn_blocking(move || {
        let deployment = network::report(&state);
        if !state.setup_required.load(Ordering::Acquire) {
            return Err(finished());
        }
        Ok(Json(
            json!({"ok":true,"username":state.config.ui_user,"deployment":deployment}),
        ))
    })
    .await
    .map_err(unavailable)?
}

pub(crate) async fn complete(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    endpoints: Option<axum::Extension<ConnectInfo<crate::ConnectionEndpoints>>>,
    headers: HeaderMap,
    payload: Result<Json<Complete>, JsonRejection>,
) -> ApiResult<Response> {
    let Json(input) = payload.map_err(invalid_body)?;
    let local = endpoints.and_then(|axum::Extension(ConnectInfo(info))| info.local);
    let digest = verify(&state, addr, local, &headers, &input.code)?;
    if input.password.chars().count() < 8 || input.password.trim().is_empty() {
        return Err(ApiError::bad_request("密码至少 8 个字符，不能全为空格"));
    }
    if is_placeholder_secret(&input.password) || input.password.trim() == "admin" {
        return Err(ApiError::bad_request("不能使用默认密码或模板中的占位密码"));
    }
    tokio::task::spawn_blocking(move || finish(&state, addr, &digest, &input.password))
        .await
        .map_err(unavailable)?
}

fn finish(state: &AppState, addr: SocketAddr, digest: &str, password: &str) -> ApiResult<Response> {
    let username = &state.config.ui_user;
    let mut current = state.password_hash.write().map_err(unavailable)?;
    if !current.is_empty() {
        return Err(finished());
    }
    let hash = auth::hash_password(password).map_err(unavailable)?;
    let token = auth::new_token().map_err(unavailable)?;
    let secret = auth::new_secret().map_err(unavailable)?;
    let exp = now_ts()
        .checked_add(state.config.token_ttl_seconds)
        .ok_or_else(|| ApiError::internal("登录有效期过长"))?;
    let mut csrf_secret = state.csrf_secret.write().map_err(unavailable)?;
    {
        let mut conn = state.db.lock_conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(unavailable)?;
        let n = tx
            .execute(
                "DELETE FROM settings WHERE key=?1 AND value=?2
             AND NOT EXISTS (SELECT 1 FROM settings WHERE key=?3)",
                [KEY, digest, auth::SETTING_PASSWORD_HASH],
            )
            .map_err(unavailable)?;
        if n != 1 {
            return Err(finished());
        }
        tx.execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2)",
            [auth::SETTING_PASSWORD_HASH, &hash],
        )
        .map_err(unavailable)?;
        tx.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)",
            [auth::SETTING_CSRF_SECRET, &secret],
        )
        .map_err(unavailable)?;
        tx.execute("DELETE FROM sessions", [])
            .map_err(unavailable)?;
        tx.execute(
            "INSERT INTO sessions(token_hash,username,exp) VALUES(?1,?2,?3)",
            params![auth::token_hash(&token), username, exp],
        )
        .map_err(unavailable)?;
        tx.commit().map_err(unavailable)?;
    }
    *current = hash;
    *csrf_secret = secret.clone();
    state.setup_required.store(false, Ordering::Release);
    drop(csrf_secret);
    drop(current);
    remove_code(&state.config.db_path);
    platform::record_audit_as(
        state,
        username,
        "initial_setup",
        None,
        &addr.ip().to_string(),
        "result=ok",
    );
    Ok(routes::session_response(state, username, &token, &secret))
}

#[cfg(test)]
mod lan_ipv6_tests {
    use super::*;
    const ADDRS: &str = "20010db8000100020000000000000010 02 40 00 80 eth0\n";
    const ROUTE: &str = "20010db8000100020000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001 eth0\n";
    fn ip(s: &str) -> Ipv6Addr { s.parse().unwrap() }
    #[test]
    fn global_ipv6_requires_owned_address_and_on_link_route() {
        let h = ip("2001:db8:1:2::10");
        let p = ip("2001:db8:1:2::20");
        assert!(on_link_global_v6(p, h, ADDRS, ROUTE));
        assert!(!on_link_global_v6(ip("2001:db8:1:3::20"), h, ADDRS, ROUTE));
        assert!(!on_link_global_v6(p, ip("2001:db8:1:2::12"), ADDRS, ROUTE));
        assert!(!on_link_global_v6(p, h, ADDRS, ""));
        assert!(!on_link_global_v6(p, h, ADDRS, &ROUTE.replace("eth0", "eth1")));
        assert!(!on_link_global_v6(p, h, &ADDRS.replace("00 80", "00 40"), ROUTE));
        assert!(!on_link_global_v6(p, h, &ADDRS.replace("02 40", "02 38"), ROUTE));
        assert!(on_link_global_v6(p, h, &ADDRS.replace("02 40", "02 80"), ROUTE));
        assert!(!on_link_global_v6(p, h, &ADDRS.replace("02 40", "02 80"), ""));
        assert!(!on_link_global_v6(p, h, ADDRS, &ROUTE.replace("00000001 eth0", "00000003 eth0")));
        let conflict = format!("{ROUTE}20010db8000100020000000000000020 80 00000000000000000000000000000000 00 fe800000000000000000000000000001 00000010 00000001 00000000 00000003 eth0\n");
        assert!(!on_link_global_v6(p, h, ADDRS, &conflict));
    }
    #[test]
    fn same_link_ipv6_uses_origin_and_forwarding_guards() {
        let peer: SocketAddr = "[2001:db8:1:2::20]:3456".parse().unwrap();
        let host="[2001:db8:1:2::10]:18080";
        let mut headers=HeaderMap::new();
        headers.insert("host",host.parse().unwrap());
        headers.insert("origin",format!("http://{host}").parse().unwrap());
        let check=|p,h| on_link_global_v6(p,h,ADDRS,ROUTE);
        let local = Some(host.parse::<SocketAddr>().unwrap());
        assert!(direct_lan_setup_with(peer,local,&headers,check));
        assert!(!direct_lan_setup_with(peer,None,&headers,check));
        assert!(!direct_lan_setup_with(peer,Some("[2001:db8:1:2::10]:9999".parse().unwrap()),&headers,check));
        assert!(!direct_lan_setup_with(peer,Some("[2001:db8:1:2::99]:18080".parse().unwrap()),&headers,check));
        assert!(!direct_lan_setup_with("[2001:db8:1:3::20]:3456".parse().unwrap(),local,&headers,check));
        headers.insert("x-forwarded-for","2001:db8:1:2::20".parse().unwrap());
        assert!(!direct_lan_setup_with(peer,local,&headers,check));
        headers.remove("x-forwarded-for");
        headers.insert("origin","http://example.test".parse().unwrap());
        assert!(!direct_lan_setup_with(peer,local,&headers,check));
    }
}

#[cfg(test)]
mod open_origin_tests {
    use super::*;
    fn headers(origin: &str, host: &str, site: Option<&str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("origin", origin.parse().unwrap());
        h.insert("host", host.parse().unwrap());
        if let Some(site) = site { h.insert("sec-fetch-site", site.parse().unwrap()); }
        h
    }
    #[test]
    fn same_origin_proxy_host_rewrite_and_legacy_host_preserving() {
        let mut h = headers("https://nas.example.test", "backend:8000", Some("same-origin"));
        assert!(open_setup_origin(&h));
        h.remove("origin");
        assert!(open_setup_origin(&h));
        h.insert("origin", "https://nas.example.test".parse().unwrap());
        h.remove("sec-fetch-site");
        assert!(!open_setup_origin(&h));
        h.insert("x-forwarded-host", "nas.example.test".parse().unwrap());
        assert!(open_setup_origin(&h));
        h.remove("x-forwarded-host");
        h.insert("forwarded", "for=192.0.2.1;host=nas.example.test;proto=https".parse().unwrap());
        assert!(open_setup_origin(&h));
        assert!(open_setup_origin(&headers("http://[::1]:18080", "[::1]:18080", None)));
        h.remove("origin");
        h.insert("referer", "http://nas.example.test/static/login".parse().unwrap());
        assert!(open_setup_origin(&h));
        h.insert("referer", "http://foreign.example.test/".parse().unwrap());
        assert!(!open_setup_origin(&h));
    }
    #[test]
    fn malformed_or_cross_site_browser_request_denied() {
        for site in ["same-site", "cross-site", "none"] {
            assert!(!open_setup_origin(&headers("https://nas.example.test", "nas.example.test", Some(site))));
        }
        for origin in ["null", "file://nas.example.test", "https://nas.example.test/path", "https://a@nas.example.test", "https://nas.example.test/"] {
            assert!(!open_setup_origin(&headers(origin, "nas.example.test", Some("same-origin"))));
        }
        let mut h = headers("https://nas.example.test", "nas.example.test", Some("same-origin"));
        h.append("origin", "https://other.example.test".parse().unwrap());
        assert!(!open_setup_origin(&h));
    }
}
