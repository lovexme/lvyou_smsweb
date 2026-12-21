//! fix2/c P1 鉴权与资源缺陷回归测试：
//! 1. POST /api/logout 对未过期 cookie 会话校验 X-CSRF-Token（过期/无效/Bearer 仍放行）；
//! 2. /api/devices、/api/audit、/api/numbers 大页码 offset 饱和乘法不溢出；
//! 3. platform::rate_check_and_add 使用 RAII 事务正常限流且调用后不残留未关闭事务；
//! 4. platform::lock_db 从 Mutex 毒化恢复而不导致整站永久 500。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::Router;
use lvyou_smsweb_rust::auth;
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::db;
use lvyou_smsweb_rust::platform;
use lvyou_smsweb_rust::{build_app, AppState};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-fix2c";

fn make_state() -> Arc<AppState> {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-fix2c-test-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut map = HashMap::new();
    map.insert(
        "BMDB".to_string(),
        dir.join("data.db").to_string_lossy().to_string(),
    );
    map.insert(
        "BMSTATIC".to_string(),
        dir.join("static").to_string_lossy().to_string(),
    );
    map.insert("BMUIPASS".to_string(), UI_PASS.to_string());
    map.insert("BMDEVALLOWLOOPBACK".to_string(), "1".to_string());
    map.insert("BMCTRLTIMEOUTMS".to_string(), "800".to_string());
    let config = Config::from_map(&map).expect("config");
    AppState::new(config).expect("state")
}

fn req(
    method: Method,
    uri: &str,
    body: Option<String>,
    cookie: Option<&str>,
    csrf: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(c) = cookie {
        builder = builder.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        builder = builder.header("x-csrf-token", t);
    }
    let mut request = builder
        .body(Body::from(body.unwrap_or_default()))
        .expect("request");
    request.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:12345".parse::<SocketAddr>().unwrap(),
    ));
    request
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, String) {
    let resp = app.clone().oneshot(request).await.expect("oneshot");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, headers, String::from_utf8_lossy(&bytes).to_string())
}

fn cookie_pair(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|c| c.starts_with(&format!("{name}=")))
        .map(|c| c.split(';').next().unwrap_or("").to_string())
}

async fn login(app: &Router) -> (String, String, String) {
    let body = json!({"username": "admin", "password": UI_PASS}).to_string();
    let (status, headers, raw) =
        send(app, req(Method::POST, "/api/login", Some(body), None, None)).await;
    assert_eq!(status, StatusCode::OK, "login body={raw}");
    let auth_pair = cookie_pair(&headers, "board_mgr_auth").expect("auth cookie");
    let csrf_pair = cookie_pair(&headers, "board_mgr_csrf").expect("csrf cookie");
    let token = auth_pair.split('=').nth(1).unwrap().to_string();
    let csrf = csrf_pair.split('=').nth(1).unwrap().to_string();
    (format!("{auth_pair}; {csrf_pair}"), csrf, token)
}

async fn get_json(app: &Router, cookie: &str, uri: &str) -> (StatusCode, Value, String) {
    let (status, _, raw) = send(app, req(Method::GET, uri, None, Some(cookie), None)).await;
    let v = serde_json::from_str(&raw).unwrap_or(Value::Null);
    (status, v, raw)
}

#[tokio::test]
async fn logout_requires_csrf_for_active_cookie_session() {
    let state = make_state();
    let app = build_app(state.clone());
    let (cookie, csrf, _) = login(&app).await;

    // 1) 带有效 cookie 但不带 X-CSRF-Token -> 403 且会话未被删除
    let (status, _, raw) = send(
        &app,
        req(
            Method::POST,
            "/api/logout",
            Some("{}".to_string()),
            Some(&cookie),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "missing csrf body={raw}");
    assert!(raw.contains("CSRF"), "body={raw}");
    let (me_status, _, me_raw) = get_json(&app, &cookie, "/api/me").await;
    assert_eq!(
        me_status,
        StatusCode::OK,
        "session must stay active: {me_raw}"
    );

    // 2) 带错误 X-CSRF-Token -> 403 且会话未被删除
    let (status, _, raw) = send(
        &app,
        req(
            Method::POST,
            "/api/logout",
            Some("{}".to_string()),
            Some(&cookie),
            Some("wrong-csrf-token"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "wrong csrf body={raw}");
    let (me_status, _, me_raw) = get_json(&app, &cookie, "/api/me").await;
    assert_eq!(
        me_status,
        StatusCode::OK,
        "session must stay active after wrong csrf: {me_raw}"
    );

    // 3) 带正确 X-CSRF-Token -> 200 且会话失效 (/api/me -> 401)
    let (status, _, raw) = send(
        &app,
        req(
            Method::POST,
            "/api/logout",
            Some("{}".to_string()),
            Some(&cookie),
            Some(&csrf),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "valid csrf logout body={raw}");
    let (me_status, _, me_raw) = get_json(&app, &cookie, "/api/me").await;
    assert_eq!(
        me_status,
        StatusCode::UNAUTHORIZED,
        "session must be revoked: {me_raw}"
    );

    // 4) 无效/已删会话不带 CSRF 仍返回 200 清 cookie
    let (status, _, raw) = send(
        &app,
        req(
            Method::POST,
            "/api/logout",
            Some("{}".to_string()),
            Some(&cookie),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "nonexistent session body={raw}");

    // 5) 已过期会话不带 CSRF 仍返回 200 清 cookie
    let expired_token = "expired-token-fix2c";
    state
        .db
        .insert_session(
            &auth::token_hash(expired_token),
            "admin",
            db::now_ts() - 60,
        )
        .expect("insert expired session");
    let expired_cookie = format!("board_mgr_auth={expired_token}");
    let (status, _, raw) = send(
        &app,
        req(
            Method::POST,
            "/api/logout",
            Some("{}".to_string()),
            Some(&expired_cookie),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "expired session body={raw}");

    // 6) Bearer 鉴权登出豁免 CSRF，返回 200 并吊销会话
    let (cookie2, _, token2) = login(&app).await;
    let mut bearer_req = req(Method::POST, "/api/logout", Some("{}".to_string()), None, None);
    bearer_req.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token2}").parse().unwrap(),
    );
    let (status, _, raw) = send(&app, bearer_req).await;
    assert_eq!(status, StatusCode::OK, "bearer logout body={raw}");
    let (me_status, _, me_raw) = get_json(&app, &cookie2, "/api/me").await;
    assert_eq!(
        me_status,
        StatusCode::UNAUTHORIZED,
        "bearer logout should revoke session: {me_raw}"
    );
}

#[tokio::test]
async fn pagination_large_page_does_not_overflow() {
    let state = make_state();
    let app = build_app(state);
    let (cookie, _, _) = login(&app).await;

    for uri in [
        "/api/devices?page=9223372036854775807&page_size=200",
        "/api/audit?page=9223372036854775807&page_size=200",
        "/api/numbers?page=9223372036854775807&page_size=200",
    ] {
        let (status, v, raw) = get_json(&app, &cookie, uri).await;
        assert_eq!(status, StatusCode::OK, "{uri} => {raw}");
        assert_eq!(v["items"], json!([]), "{uri} => {raw}");
    }
}

#[test]
fn rate_check_and_add_enforces_limit_and_leaves_db_clean() {
    let state = make_state();
    assert_eq!(
        platform::rate_check_and_add(&state, "fix2c_rate", "k1", 2, 60),
        Ok(true)
    );
    assert_eq!(
        platform::rate_check_and_add(&state, "fix2c_rate", "k1", 2, 60),
        Ok(true)
    );
    assert_eq!(
        platform::rate_check_and_add(&state, "fix2c_rate", "k1", 2, 60),
        Ok(false)
    );

    // 验证单连接未停留在开启事务状态，且后续需要事务的写操作正常提交
    {
        let mut conn = state.db.0.lock().unwrap();
        assert!(conn.is_autocommit(), "connection must return to autocommit");
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .expect("begin follow-up transaction");
        tx.execute(
            "INSERT INTO settings(key,value) VALUES('fix2c_tx_probe','ok') \
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [],
        )
        .expect("write inside follow-up transaction");
        tx.commit().expect("commit follow-up transaction");
    }

    assert!(
        state.db.cleanup_push_events(7, db::now_ts()).is_ok(),
        "db transaction helper should succeed after rate_check_and_add"
    );
    assert_eq!(
        platform::rate_check_and_add(&state, "fix2c_rate", "k2", 1, 60),
        Ok(true)
    );
}

#[test]
fn lock_db_recovers_from_poisoned_mutex() {
    let state = make_state();
    let state_for_panic = state.clone();
    let _ = std::thread::spawn(move || {
        let _guard = state_for_panic.db.0.lock().unwrap();
        panic!("simulate panic while holding db mutex");
    })
    .join();

    assert!(state.db.0.is_poisoned(), "mutex should be poisoned");
    assert_eq!(
        platform::rate_check_and_add(&state, "fix2c_poison", "k1", 2, 60),
        Ok(true),
        "platform::lock_db 应从毒化锁恢复而不是永久报错"
    );
}
