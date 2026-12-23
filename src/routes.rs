//! HTTP 路由与鉴权中间件。路径/字段对齐原版：
//! - POST /api/login {password} (兼容 {username,password}) -> {ok,username,expiresIn} + 双 cookie
//! - GET  /api/me -> {ok,username,expiresIn}
//! - POST /api/logout -> {ok}
//! - GET  /api/health -> {status,db,version,message}（200/503）
//! - POST /api/change-password {current_password,new_password} -> {ok}
//!   （阶段0新增接口骨架并已实现后端逻辑：原版无改密 API、lvyou pass
//!   不生效 P0-3；前端设置页接入属后续阶段）
//! 错误统一 {"detail": "..."} + 真实状态码，不假成功。

use crate::auth;
use crate::db::now_ts;
use crate::error::{ApiError, ApiResult};
use crate::platform::{self, RequestAuditContext};
use crate::AppState;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Extension, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use sha2::Digest;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

// 原版登录限流默认值（backend/main.py）：IP 5 次/60s、账号 10 次/600s，
// 只计失败。对应 BMLOGINRATELIMIT 等 env 调参属后续阶段，阶段0用默认值。
const LOGIN_IP_LIMIT: i64 = 5;
const LOGIN_IP_PERIOD: i64 = 60;
const LOGIN_USER_LIMIT: i64 = 10;
const LOGIN_USER_PERIOD: i64 = 600;

/// 后端版本单一事实源（health 响应引用此处，勿再写死字面量）。
/// v5.1.0 及以前保持原版后端 "5.1"（原版 health/FastAPI version
/// 均为 5.1）；v5.1.1 起 health 返回完整三段版本，与 Cargo.toml、
/// frontend/package.json 三处对齐。原版前端设置页写死 v5.2.0 与
/// 后端不一致（F-24），前端已改为展示 /api/health 的 version。
/// 直接使用 Cargo 包版本。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const PLACEHOLDER_INDEX: &str =
    "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\
<title>Board LAN Hub</title></head><body><h1>Board LAN Hub</h1>\
<p>UI 未构建（占位页）。先构建前端并重新编译嵌入，或设置 BMSTATIC \
指向已构建的 dist 目录后重启。</p></body></html>";

fn extract_token(state: &AppState, headers: &HeaderMap) -> (String, bool) {
    if let Some(v) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(t) = v.trim().strip_prefix("Bearer ") {
            let t = t.trim();
            if !t.is_empty() {
                return (t.to_string(), false);
            }
        }
    }
    let cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
    let token = auth::cookie_value(cookie, &state.config.auth_cookie_name).unwrap_or_default();
    (token, true)
}

fn json_ok(body: Value) -> Response {
    (StatusCode::OK, Json(body)).into_response()
}

fn append_cookie(resp: &mut Response, cookie: String) {
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
}

fn clear_auth_cookies(state: &AppState, resp: &mut Response) {
    let cfg = &state.config;
    // Prefix-restricted cookies (__Host-/__Secure-/__Http-) also require
    // their original security attributes on the expiry Set-Cookie.
    append_cookie(resp, auth::auth_cookie(&cfg.auth_cookie_name, "", 0,
        cfg.cookie_secure, &cfg.cookie_samesite));
    append_cookie(resp, auth::csrf_cookie(&cfg.csrf_cookie_name, "", 0,
        cfg.cookie_secure, &cfg.cookie_samesite));
}

/// 包括框架拒绝的请求在内，设置与会话接口不允许代理或浏览器缓存。
pub(crate) async fn no_store(req: Request, next: Next) -> Response {
    let path = req.uri().path();
    // API responses may contain device credentials, phone numbers and messages.
    // Static hashed assets retain their existing cache policy.
    let sensitive = path.starts_with("/api/");
    let mut resp = next.run(req).await;
    if sensitive {
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    resp
}

/// 鉴权 + CSRF 中间件（对应原版 token_auth_mw）。
/// 公开：非 /api/* 路径（SPA fallback/静态）、/api/login、/api/health、
/// /api/logout（刻意偏离：原版过期后 logout 被中间件挡住清不了 cookie，
/// 这里允许过期/无效会话清 cookie；有效 cookie 会话的 CSRF 校验在
/// logout handler 内完成）、OPTIONS。
pub async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    let method = req.method().clone();
    platform::note_http_request(&path);
    // 审计上下文注入（阶段2 D路）：client_ip 取连接对端（不信任
    // X-Forwarded-For——原版 BMTRUSTEDPROXYHOPS 未实现，反代后
    // 审计 IP 为代理地址，见报告未实现项）；username 鉴权通过后
    // 回填会话用户名，公开路径为空串。handler 可经
    // Extension<RequestAuditContext> 取用，不改变现有 handler 签名
    // （不取用者无影响）。
    // Keep the established peer-only contract for all business handlers and
    // tests. The production server additionally attaches the local endpoint.
    if let Some(ConnectInfo(endpoints)) = req.extensions().get::<ConnectInfo<crate::ConnectionEndpoints>>().copied() {
        req.extensions_mut().insert(ConnectInfo(endpoints.peer));
    }
    let connect_info = req.extensions().get::<ConnectInfo<SocketAddr>>().copied();
    req.extensions_mut()
        .insert(RequestAuditContext::from_connect_info(
            String::new(),
            connect_info.as_ref(),
        ));
    if matches!(
        path.as_str(),
        "/api/setup/status" | "/api/setup/inspect" | "/api/setup/complete"
    ) {
        return next.run(req).await;
    }
    // 设置完成前，设备推送和登录也不能创建数据或会话。
    if state
        .setup_required
        .load(std::sync::atomic::Ordering::Acquire)
        && path.starts_with("/api/")
        && path != "/api/health"
    {
        return ApiError::unauthorized("请先完成管理员初始化").into_response();
    }
    // v1.2 A路：推送接收端豁免登录/CSRF（设备无会话，靠
    // BMPUSHSECRET + 私网来源 + 限流把关，见 push.rs）。
    // 豁免 POST/GET /api/push/device 与 /api/push/{secret}
    // （单段路径，v5.4.0 P1-9 GET 形态）；GET /api/push/status
    // 仍须登录。注意：未来若在 /api/push/ 下新增单段路由，
    // 会落入此豁免，
    // 须自带鉴权或先收紧此处。
    let is_push_receive = matches!(method, Method::POST | Method::GET)
        && (path == "/api/push/device"
            || (path.starts_with("/api/push/")
                && path != "/api/push/status"
                && !path["/api/push/".len()..].contains('/')
                && path.len() > "/api/push/".len()));
    if method == Method::OPTIONS
        || !path.starts_with("/api/")
        || is_push_receive
        || matches!(path.as_str(), "/api/login" | "/api/health" | "/api/logout")
    {
        return next.run(req).await;
    }
    let (token, via_cookie) = extract_token(&state, req.headers());
    if token.is_empty() {
        return ApiError::unauthorized("未登录或登录已失效").into_response();
    }
    let record = match state.db.get_session(&auth::token_hash(&token)) {
        Ok(r) => r,
        Err(_) => return ApiError::internal("服务器内部错误").into_response(),
    };
    let Some((username, exp)) = record else {
        return ApiError::unauthorized("未登录或登录已失效").into_response();
    };
    if exp <= now_ts() {
        let _ = state.db.delete_session(&auth::token_hash(&token));
        return ApiError::unauthorized("登录已过期，请重新登录").into_response();
    }
    if via_cookie
        && matches!(
            method,
            Method::POST | Method::PUT | Method::PATCH | Method::DELETE
        )
    {
        let provided = req
            .headers()
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .trim()
            .to_string();
        let secret = match state.csrf_secret.read() {
            Ok(s) => s.clone(),
            Err(_) => return ApiError::internal("服务器内部错误").into_response(),
        };
        if !auth::csrf_matches(&secret, &token, &provided) {
            return ApiError::forbidden("CSRF token 缺失或不匹配").into_response();
        }
    }
    // 鉴权（含 CSRF）通过后回填真实会话用户名供审计取用。
    req.extensions_mut()
        .insert(RequestAuditContext::from_connect_info(
            username,
            connect_info.as_ref(),
        ));
    next.run(req).await
}

fn parse_json_body(body: &Bytes) -> ApiResult<Value> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| ApiError::bad_request("请求体格式错误"))?;
    if !value.is_object() {
        return Err(ApiError::bad_request("请求体格式错误"));
    }
    Ok(value)
}

fn str_field(body: &Value, key: &str) -> ApiResult<String> {
    match body.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(ApiError::bad_request("请求体格式错误")),
        None => Ok(String::new()),
    }
}

pub async fn login(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_json_body(&body)?;
    // 单管理员密码模式：新客户端不传 username，服务端使用既有内部身份。
    // 旧客户端显式传用户名仍按原契约校验；null/数字等不视为省略。
    let legacy_username = body.get("username").is_some();
    let username = if legacy_username {
        str_field(&body, "username")?.trim().to_string()
    } else {
        state.config.ui_user.clone()
    };
    let password = str_field(&body, "password")?;
    let client_ip = addr.ip().to_string();
    // 两种请求格式访问同一管理员，统一限流桶，不能通过切换格式或
    // 伪造用户名分散账号维度计数。保留与旧版正确账号相同的持久化键。
    let user_key = state.config.ui_user.to_ascii_lowercase();

    // 限流（阶段2 D路原子化）：验凭据前以 rate_check_and_add 原子
    // 预留额度（单事务计数+插入），防并发失败穿透（原版 count/add
    // 两事务可穿透，F-15）。语义保持原版「只计失败」：凭据失败保留
    // 预留行即计数；成功释放 IP 预留并清用户计数（见下）。副作用：
    // 同 IP 并发成功登录短暂占用额度，超并发上限的请求得 429，
    // 串行成功登录不受影响。DB 异常 fail-closed 500（原版 fail-open，
    // P1 刻意偏离），且释放已预留维度不留残计数。
    let audit_user = if username.is_empty() { "-" } else { &username };
    let ip_reserved = platform::rate_check_and_add(
        &state,
        "login_ip",
        &client_ip,
        LOGIN_IP_LIMIT,
        LOGIN_IP_PERIOD,
    )
    .map_err(|_| ApiError::internal("服务器内部错误"))?;
    if !ip_reserved {
        platform::note_login_failure("rate_limited_ip");
        platform::record_audit_as(
            &state,
            audit_user,
            "login_blocked",
            None,
            &client_ip,
            "result=ratelimit_ip",
        );
        return Err(ApiError::too_many_requests("登录尝试过于频繁，请稍后再试"));
    }
    if !user_key.is_empty() {
        match platform::rate_check_and_add(
            &state,
            "login_user",
            &user_key,
            LOGIN_USER_LIMIT,
            LOGIN_USER_PERIOD,
        ) {
            Ok(true) => {}
            Ok(false) => {
                let _ = platform::rate_release_one(&state, "login_ip", &client_ip);
                platform::note_login_failure("rate_limited_user");
                platform::record_audit_as(
                    &state,
                    audit_user,
                    "login_blocked",
                    None,
                    &client_ip,
                    "result=ratelimit_user",
                );
                return Err(ApiError::too_many_requests(
                    "登录尝试过于频繁，请稍后再试",
                ));
            }
            Err(_) => {
                let _ = platform::rate_release_one(&state, "login_ip", &client_ip);
                return Err(ApiError::internal("服务器内部错误"));
            }
        }
    }

    // 内部错误路径释放预留：非凭据失败不计数（只计失败语义）。
    let release_reservations = |state: &AppState| {
        let _ = platform::rate_release_one(state, "login_ip", &client_ip);
        if !user_key.is_empty() {
            let _ = platform::rate_release_one(state, "login_user", &user_key);
        }
    };
    let stored_hash = match state.password_hash.read() {
        Ok(h) => h.clone(),
        Err(_) => {
            release_reservations(&state);
            return Err(ApiError::internal("服务器内部错误"));
        }
    };
    // 用户名常量时间比较 + argon2 校验；两者都算，避免短路泄漏。
    let user_ok = auth::ct_eq(&username, &state.config.ui_user);
    let pass_ok = auth::verify_password(&password, &stored_hash);
    if !(user_ok && pass_ok) {
        // 预留行保留即失败计数（两维度各 1，与原版一致）。
        platform::note_login_failure("bad_credentials");
        platform::record_audit_as(
            &state,
            audit_user,
            "login_fail",
            None,
            &client_ip,
            "result=bad_credentials",
        );
        return Err(ApiError::unauthorized(if legacy_username {
            "用户名或密码错误"
        } else {
            "密码错误"
        }));
    }
    // Argon2 在锁外运行；提交会话前复核快照，并与改密使用相同锁序
    // password_hash -> csrf_secret -> DB。这样旧密码验证在途时，改密
    // 要么撤销先创建的会话，要么使旧快照失效，不能在撤销后重建会话。
    let hash_guard = match state.password_hash.read() {
        Ok(h) => h,
        Err(_) => {
            release_reservations(&state);
            return Err(ApiError::internal("服务器内部错误"));
        }
    };
    if *hash_guard != stored_hash {
        release_reservations(&state);
        return Err(ApiError::unauthorized("密码已变更，请重新登录"));
    }
    let secret_guard = match state.csrf_secret.read() {
        Ok(s) => s,
        Err(_) => {
            release_reservations(&state);
            return Err(ApiError::internal("服务器内部错误"));
        }
    };
    // 成功：释放 IP 预留（IP 只计失败、成功不清历史失败计数，
    // 与原版一致）；用户维度全清（原版 reset 语义，含本次预留）。
    let _ = platform::rate_release_one(&state, "login_ip", &client_ip);
    if !user_key.is_empty() {
        let _ = state.db.rate_reset("login_user", &user_key);
    }
    let _ = state.db.cleanup_expired_sessions();
    let token = auth::new_token().map_err(|_| ApiError::internal("服务器内部错误"))?;
    let exp = now_ts()
        .checked_add(state.config.token_ttl_seconds)
        .ok_or_else(|| ApiError::internal("服务器内部错误"))?;
    state
        .db
        .insert_session(&auth::token_hash(&token), &username, exp)
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let secret = secret_guard.clone();
    drop(secret_guard);
    drop(hash_guard);
    platform::record_audit_as(&state, &username, "login", None, &client_ip, "result=ok");
    Ok(session_response(&state, &username, &token, &secret))
}

pub(crate) fn session_response(
    state: &AppState,
    username: &str,
    token: &str,
    secret: &str,
) -> Response {
    let csrf = auth::csrf_for_token(secret, token);
    // 不在 JSON 体回显 token（原版 FIX(M1)），只走 httpOnly cookie。
    let mut resp = json_ok(json!({
        "ok": true,
        "username": username,
        "expiresIn": state.config.token_ttl_seconds,
        "csrf_cookie_name": &state.config.csrf_cookie_name,
        "session_generation": auth::session_generation(&token),
    }));
    let cfg = &state.config;
    append_cookie(
        &mut resp,
        auth::auth_cookie(
            &cfg.auth_cookie_name,
            token,
            cfg.token_ttl_seconds,
            cfg.cookie_secure,
            &cfg.cookie_samesite,
        ),
    );
    append_cookie(
        &mut resp,
        auth::csrf_cookie(
            &cfg.csrf_cookie_name,
            &csrf,
            cfg.token_ttl_seconds,
            cfg.cookie_secure,
            &cfg.cookie_samesite,
        ),
    );
    resp
}

pub async fn me(State(state): State<Arc<AppState>>, headers: HeaderMap) -> ApiResult<Response> {
    let (token, _) = extract_token(&state, &headers);
    if token.is_empty() {
        return Err(ApiError::unauthorized("未登录"));
    }
    let record = state
        .db
        .get_session(&auth::token_hash(&token))
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let Some((username, exp)) = record else {
        return Err(ApiError::unauthorized("未登录"));
    };
    if exp <= now_ts() {
        let _ = state.db.delete_session(&auth::token_hash(&token));
        return Err(ApiError::unauthorized("登录已过期，请重新登录"));
    }
    Ok(json_ok(json!({
        "ok": true,
        "username": username,
        "expiresIn": (exp - now_ts()).max(0),
        "csrf_cookie_name": &state.config.csrf_cookie_name,
        "session_generation": auth::session_generation(&token),
    })))
}

pub async fn logout(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    ctx: Option<Extension<RequestAuditContext>>,
) -> ApiResult<Response> {
    let (token, via_cookie) = extract_token(&state, &headers);
    // A browser retry must revoke only the session it originally intended to
    // revoke. Do not interpret a new session in a shared cookie jar as that one.
    let guarded = if let Some(expected) = headers.get("x-session-generation") {
        let expected = expected.to_str().ok().filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| ApiError::bad_request("无效会话标识"))?;
        if !token.is_empty() && !auth::ct_eq(expected, &auth::session_generation(&token)) {
            return Err(ApiError::new(StatusCode::CONFLICT, "会话已变化，旧注销请求未执行"));
        }
        true
    } else {
        false
    };
    let mut audit_user = None;
    if !token.is_empty() {
        let token_hash = auth::token_hash(&token);
        let (session_exists, valid_user) = match state.db.get_session(&token_hash) {
            Err(_) => return Err(ApiError::internal("服务器内部错误")),
            Ok(Some((username, exp))) if exp > now_ts() => {
                if via_cookie {
                    let provided = headers
                        .get("x-csrf-token")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .trim();
                    let secret = state.csrf_secret.read()
                        .map_err(|_| ApiError::internal("服务器内部错误"))?.clone();
                    if !auth::csrf_matches(&secret, &token, provided) {
                        return Err(ApiError::forbidden("CSRF token 缺失或不匹配"));
                    }
                }
                (true, Some(username))
            }
            // Unauthenticated/expired requests are idempotent and must not
            // create persistent audit rows.
            Ok(Some(_)) => (true, None),
            Ok(None) => (false, None),
        };
        // Only the request which actually deletes a valid session gets an
        // audit row. Keep database failures fail closed.
        if session_exists {
            let deleted = state.db.lock_conn()
                .execute("DELETE FROM sessions WHERE token_hash=?1", [&token_hash])
                .map_err(|_| ApiError::internal("服务器内部错误"))?;
            if deleted == 1 {
                audit_user = valid_user;
            }
        }
    }
    if let Some(user) = audit_user {
        let client_ip = ctx.map(|Extension(c)| c.client_ip).unwrap_or_default();
        platform::record_audit_as(&state, &user, "logout", None, &client_ip, "result=ok");
    }
    let mut resp = json_ok(json!({ "ok": true }));
    // Legacy API clients retain the original cookie clearing contract.
    // Guarded browser requests revoke durable credentials but never write
    // stale cookie-clearing headers after another tab's successful login.
    // The invalid HttpOnly cookie is harmless and expires normally; the next
    // login overwrites it.
    if !guarded {
        clear_auth_cookies(&state, &mut resp);
    }
    Ok(resp)
}

/// 改密（阶段0后端已实现，前端接入后续阶段）：校验当前口令后写新
/// argon2 哈希、轮换 CSRF 密钥、吊销全部会话并清 cookie，要求重登。
/// 重启后以 DB 哈希为准，旧 env 口令不再有效——改密真正生效。
pub async fn change_password(
    State(state): State<Arc<AppState>>,
    ctx: Option<Extension<RequestAuditContext>>,
    body: Bytes,
) -> ApiResult<Response> {
    let (audit_user, client_ip) = match ctx {
        Some(Extension(c)) if !c.username.is_empty() => (c.username, c.client_ip),
        Some(Extension(c)) => (state.config.ui_user.clone(), c.client_ip),
        None => (state.config.ui_user.clone(), String::new()),
    };
    let body = parse_json_body(&body)?;
    let current = str_field(&body, "current_password")?;
    let new_password = str_field(&body, "new_password")?;
    if new_password.chars().count() < 8 || new_password.trim().is_empty() {
        return Err(ApiError::bad_request("新密码至少 8 个字符，不能全为空格"));
    }
    if new_password.trim() == "admin" || crate::config::is_placeholder_secret(&new_password) {
        return Err(ApiError::bad_request("不能使用默认密码或模板中的占位密码"));
    }
    if new_password == current {
        return Err(ApiError::bad_request("新口令不能与当前口令相同"));
    }
    // 当前口令校验限流（阶段2 安全审查）：已登录会话被盗时防爆破
    // 当前口令。原子预留、只计失败（成功释放），5 次/600s 按 IP
    // （无 ConnectInfo 时按用户）；DB 异常 fail-closed。
    let rate_key = if client_ip.is_empty() {
        audit_user.clone()
    } else {
        client_ip.clone()
    };
    match platform::rate_check_and_add(&state, "change_password", &rate_key, 5, 600) {
        Ok(true) => {}
        Ok(false) => {
            return Err(ApiError::too_many_requests("尝试过于频繁，请稍后再试"));
        }
        Err(_) => return Err(ApiError::internal("服务器内部错误")),
    }
    let stored_hash = match state.password_hash.read() {
        Ok(h) => h.clone(),
        Err(_) => {
            let _ = platform::rate_release_one(&state, "change_password", &rate_key);
            return Err(ApiError::internal("服务器内部错误"));
        }
    };
    if auth::verify_password(&current, &stored_hash) {
        let _ = platform::rate_release_one(&state, "change_password", &rate_key);
    } else {
        platform::record_audit_as(
            &state,
            &audit_user,
            "change_password_fail",
            None,
            &client_ip,
            "result=bad_current_password",
        );
        return Err(ApiError::unauthorized("当前口令错误"));
    }
    let new_hash =
        auth::hash_password(&new_password).map_err(|_| ApiError::internal("服务器内部错误"))?;
    let new_secret = auth::new_secret().map_err(|_| ApiError::internal("服务器内部错误"))?;
    // 与首次设置、登录统一锁序；仅在锁内确认快照并提交，昂贵的
    // Argon2 校验和生成已在锁外完成。并发改密仅允许一个提交成功。
    let mut hash_guard = state.password_hash.write()
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    if *hash_guard != stored_hash {
        return Err(ApiError::new(StatusCode::CONFLICT, "密码已变更，请重新登录"));
    }
    let mut secret_guard = state.csrf_secret.write()
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    {
        let mut conn = state.db.lock_conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| ApiError::internal("服务器内部错误"))?;
        let changed = tx.execute(
            "UPDATE settings SET value=?1 WHERE key=?2 AND value=?3",
            rusqlite::params![&new_hash, auth::SETTING_PASSWORD_HASH, &stored_hash],
        ).map_err(|_| ApiError::internal("服务器内部错误"))?;
        if changed != 1 {
            return Err(ApiError::new(StatusCode::CONFLICT, "密码已变更，请重新登录"));
        }
        tx.execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            rusqlite::params![auth::SETTING_CSRF_SECRET, &new_secret],
        ).map_err(|_| ApiError::internal("服务器内部错误"))?;
        tx.execute("DELETE FROM sessions", [])
            .map_err(|_| ApiError::internal("服务器内部错误"))?;
        tx.commit().map_err(|_| ApiError::internal("服务器内部错误"))?;
    }
    *hash_guard = new_hash;
    *secret_guard = new_secret;
    drop(secret_guard);
    drop(hash_guard);
    platform::record_audit_as(
        &state,
        &audit_user,
        "change_password",
        None,
        &client_ip,
        "result=ok sessions_revoked=all",
    );
    let mut resp = json_ok(json!({ "ok": true }));
    clear_auth_cookies(&state, &mut resp);
    Ok(resp)
}

/// 登录后才可获取。保持健康端点最小化，网卡与磁盘检查移到阻塞线程。
pub async fn deployment(State(state): State<Arc<AppState>>) -> Response {
    match tokio::task::spawn_blocking(move || crate::network::report(&state)).await {
        Ok(report) => json_ok(report),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"detail":"读取部署诊断失败，请稍后重试"})),
        )
            .into_response(),
    }
}

pub async fn health(State(state): State<Arc<AppState>>) -> Response {
    // 字段/文案/版本与原版 routes/auth.py health() 一致，version
    // 取单一事实源 VERSION。刻意偏离（F-24）：DB 异常细节只记
    // 服务端日志、不回显 db_error（公开端点不泄漏内部错误；
    // 依赖 db_error 的监控需改看 status/db + 503）。
    match state.db.health_check() {
        Ok(()) => json_ok(json!({
            "status": "ok",
            "db": "ok",
            "version": VERSION,
            "message": "Board LAN Hub API is running",
        })),
        Err(e) => {
            eprintln!("health db check failed: {e}");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "status": "degraded",
                    "db": "error",
                    "version": VERSION,
                    "message": "Board LAN Hub API is running",
                })),
            )
                .into_response()
        }
    }
}

// ---------- 静态托管（阶段3 C路：rust-embed 嵌入 + BMSTATIC 覆盖） ----------
//
// 优先级（docs/frontend-deploy.md §2.5/§2.6）：
// 1. /api/* 未知 -> JSON 404，绝不 fallback 到 index。
// 2. /static/assets/* 等真实文件命中才返回，未命中 404（不拿 HTML 冒充 JS）。
// 3. 其余 GET/HEAD 且 Accept 允许 HTML（缺失/*/*/text/html）-> index.html
//    （覆盖 /、/static/、/static/dashboard 等深链，修 P0-5 后端半边）；
//    显式非 HTML Accept 的未知路径 404，非 GET/HEAD 未知路径 JSON 404。
// 来源：BMSTATIC 设了用外部目录（热替换 UI/调试逃生口），未设用编译期
// 嵌入的 frontend/dist（单二进制）。dist 缺失时 build.rs 生成占位 index，
// cargo build/test 不挂（占位页明示未构建）。

/// 编译期嵌入的前端 dist。debug 构建（未开 debug-embed）运行时读
/// frontend/dist 文件系统，release 真嵌入进二进制。
#[derive(rust_embed::RustEmbed)]
#[folder = "frontend/dist"]
struct EmbeddedDist;

/// BMSTATIC 显式设置（含经 BMCONFIG 设置、恰为旧默认路径）才用外部目录，
/// 否则用内嵌 dist。config.static_dir 为 Option，无判定歧义（集成修复）。
fn external_static_dir(state: &AppState) -> Option<PathBuf> {
    state.config.static_dir.clone()
}

fn content_type(rel: &str) -> &'static str {
    match rel.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// 百分号解码（路径段）；非法序列原样保留，解码后仍做穿越检查。
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 规范化相对路径为 posix 形式（防目录穿越）：拒绝 `..`、反斜杠、NUL。
fn safe_rel(rel: &str) -> Option<String> {
    let decoded = percent_decode(rel);
    if decoded.contains('\\') || decoded.contains('\0') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in decoded.split('/') {
        match seg {
            "" | "." => {}
            ".." => return None,
            _ => parts.push(seg),
        }
    }
    Some(parts.join("/"))
}

/// Vite 产物文件名含内容 hash（如 assets/index-AbCd1234.js、
/// assets/Dashboard-XyZ_9876.css）：stem 以 -<8+ 位 hash> 结尾。
fn is_hashed_asset(rel: &str) -> bool {
    if !rel.starts_with("assets/") {
        return false;
    }
    let file = rel.rsplit('/').next().unwrap_or("");
    let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
    match stem.rsplit_once('-') {
        Some((_, hash)) => {
            hash.len() >= 8
                && hash
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        }
        None => false,
    }
}

fn cache_control(rel: &str) -> &'static str {
    if rel == "index.html" {
        // 可存但必须 revalidate（配 ETag），升级后立刻拿到新 chunk 引用。
        "no-cache"
    } else if is_hashed_asset(rel) {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    }
}

fn etag_for(bytes: &[u8]) -> String {
    let digest = sha2::Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2 + 2);
    hex.push('"');
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex.push('"');
    hex
}

fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
    let Some(v) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    v.split(',').any(|candidate| {
        let c = candidate
            .trim()
            .strip_prefix("W/")
            .unwrap_or(candidate.trim());
        c == "*" || c == etag
    })
}

fn apply_security_headers(resp: &mut Response) {
    let h = resp.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
}

/// 静态文件响应：Content-Type + Cache-Control + ETag/304 + 安全头；
/// HEAD 只回头不回体（Content-Length 为真实长度）。
fn static_response(rel: &str, bytes: Vec<u8>, method: &Method, headers: &HeaderMap) -> Response {
    let etag = etag_for(&bytes);
    let mut builder = Response::builder()
        .header(header::CACHE_CONTROL, cache_control(rel))
        .header(header::ETAG, &etag);
    if if_none_match_matches(headers, &etag) {
        let mut resp = builder
            .status(StatusCode::NOT_MODIFIED)
            .body(axum::body::Body::empty())
            .expect("304 response");
        apply_security_headers(&mut resp);
        return resp;
    }
    builder = builder
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type(rel))
        .header(header::CONTENT_LENGTH, bytes.len());
    let body = if *method == Method::HEAD {
        axum::body::Body::empty()
    } else {
        axum::body::Body::from(bytes)
    };
    let mut resp = builder.body(body).expect("static response");
    apply_security_headers(&mut resp);
    resp
}

fn json_404(detail: &str) -> Response {
    let mut resp = ApiError::not_found(detail).into_response();
    apply_security_headers(&mut resp);
    resp
}

/// Accept 是否允许 HTML：缺失、含 text/html 或 */* 视为允许
/// （浏览器导航与 curl 默认均可）；显式只收 JSON 等非 HTML 时不 fallback。
fn accepts_html(headers: &HeaderMap) -> bool {
    match headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()) {
        None => true,
        Some(v) => v.contains("text/html") || v.contains("*/*"),
    }
}

/// 按来源读文件：BMSTATIC 外部目录优先，未设用嵌入 dist。
async fn load_static(state: &AppState, rel: &str) -> Option<Vec<u8>> {
    if rel.contains(".setup-code") {
        return None;
    }
    if let Some(dir) = external_static_dir(state) {
        let root = tokio::fs::canonicalize(dir).await.ok()?;
        // BMSTATIC 误指向数据卷或其父目录时，回退到内嵌前端，隔离数据库、备份和设置码。
        let db = tokio::fs::canonicalize(&state.config.db_path).await.ok()?;
        if db.starts_with(&root) {
            return EmbeddedDist::get(rel).map(|f| f.data.into_owned());
        }
        let path = tokio::fs::canonicalize(root.join(rel)).await.ok()?;
        if !path.starts_with(&root) || path.file_name()?.to_string_lossy().contains(".setup-code") {
            return None;
        }
        return tokio::fs::read(path).await.ok();
    }
    EmbeddedDist::get(rel).map(|f| f.data.into_owned())
}

async fn serve_index(state: &AppState, method: &Method, headers: &HeaderMap) -> Response {
    match load_static(state, "index.html").await {
        Some(bytes) => static_response("index.html", bytes, method, headers),
        // 外部目录缺 index / 嵌入被删（debug 读文件系统时）: 占位页，
        // 不假装真 UI 已就绪。
        None => static_response(
            "index.html",
            PLACEHOLDER_INDEX.as_bytes().to_vec(),
            method,
            headers,
        ),
    }
}

fn has_file_extension(rel: &str) -> bool {
    let last = rel.rsplit('/').next().unwrap_or("");
    last.rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
}

/// SPA fallback + 静态托管（原版无 fallback、刷新深链 404，P0-5 刻意偏离补齐）。
pub async fn fallback(State(state): State<Arc<AppState>>, req: Request) -> Response {
    let method = req.method().clone();
    let headers = req.headers().clone();
    let path = req.uri().path().to_string();

    if path == "/api" || path.starts_with("/api/") {
        return json_404("接口不存在");
    }
    if method != Method::GET && method != Method::HEAD {
        return json_404("接口不存在");
    }

    if path == "/static" || path == "/static/" {
        if accepts_html(&headers) {
            return serve_index(&state, &method, &headers).await;
        }
        return json_404("静态文件不存在");
    }

    if let Some(rel_raw) = path.strip_prefix("/static/") {
        let Some(rel) = safe_rel(rel_raw) else {
            return json_404("静态文件不存在");
        };
        if rel.is_empty() || rel == "index.html" {
            if accepts_html(&headers) {
                return serve_index(&state, &method, &headers).await;
            }
            return json_404("静态文件不存在");
        }
        if let Some(bytes) = load_static(&state, &rel).await {
            return static_response(&rel, bytes, &method, &headers);
        }
        // 未命中：assets 与带扩展名文件一律 404 不 fallback；
        // 无扩展名深链（/static/dashboard 等）按 SPA 路由回 index。
        if rel.starts_with("assets/") || has_file_extension(&rel) || !accepts_html(&headers) {
            return json_404("静态文件不存在");
        }
        return serve_index(&state, &method, &headers).await;
    }

    // 非 /static 路径：/ 与前端深链回 index；带扩展名的根路径文件
    // （如 /favicon.ico）先查 dist 根，查不到 404 不回 index。
    let rel = safe_rel(path.trim_start_matches('/')).unwrap_or_default();
    if !rel.is_empty() && has_file_extension(&rel) {
        if let Some(bytes) = load_static(&state, &rel).await {
            return static_response(&rel, bytes, &method, &headers);
        }
        return json_404("静态文件不存在");
    }
    if accepts_html(&headers) {
        return serve_index(&state, &method, &headers).await;
    }
    json_404("接口不存在")
}
