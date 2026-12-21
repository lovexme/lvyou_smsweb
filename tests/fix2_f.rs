//! fix2/f 阻断级缺陷回归测试：
//! 1. POST /api/logout 在 get_session 返回 DB 错误时 fail-closed 返回 500（不跳过 CSRF 校验、不清 cookie）；
//! 2. regex_shim 回溯引擎并发超过上限时在超时预算内有界等待空位，不因零等待误报 Timeout；
//! 3. Db::lock_conn 统一毒化恢复（clear_poison + ROLLBACK）：持锁线程 panic 后
//!    health_check、rate_check_and_add 与 HTTP GET /api/health 均恢复正常。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::Router;
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::platform;
use lvyou_smsweb_rust::regex_shim::{
    compile, count_matches, replace_all_with_hits_and_timeout, EngineKind,
};
use lvyou_smsweb_rust::{build_app, AppState};
use serde_json::Value;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::time::Duration;
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-fix2f";

fn make_state() -> Arc<AppState> {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-fix2f-test-{}-{n}", std::process::id()));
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

#[tokio::test]
async fn logout_returns_500_on_get_session_db_error() {
    let state = make_state();
    let app = build_app(state.clone());

    // 破坏 sessions 表，使 state.db.get_session(&token_hash) 返回 Err(_)
    state
        .db
        .lock_conn()
        .execute_batch("DROP TABLE sessions;")
        .expect("drop sessions table");

    let (status, headers, raw) = send(
        &app,
        req(
            Method::POST,
            "/api/logout",
            Some("{}".to_string()),
            Some("board_mgr_auth=fake-session-token"),
            None,
        ),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "DB 异常时 logout 应返回 500 而不是 fail-open 绕过 CSRF: body={raw}"
    );
    assert!(
        headers.get(header::SET_COOKIE).is_none(),
        "DB 异常返回 500 时不应清除认证 cookie"
    );
}

#[test]
fn fancy_regex_concurrent_burst_waits_for_slot_instead_of_immediate_timeout() {
    let compiled = Arc::new(compile(r#"(?<="wps":")[^"]*(?=","uip")"#, "").expect("compile"));
    assert_eq!(compiled.engine_kind(), EngineKind::Backtracking);

    let workers = 12usize;
    let barrier = Arc::new(Barrier::new(workers));
    let mut handles = Vec::with_capacity(workers);

    for i in 0..workers {
        let re = Arc::clone(&compiled);
        let b = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            let input = format!(r#"{{"wps":"old-{i}","uip":"192.168.1.10"}}"#);
            let expected = format!(r#"{{"wps":"new-{i}","uip":"192.168.1.10"}}"#);
            b.wait();
            let hits = count_matches(&re, &input).expect("count_matches should wait for slot");
            assert_eq!(hits, 1);
            let (out, replaced) = replace_all_with_hits_and_timeout(
                &re,
                &input,
                &format!("new-{i}"),
                Duration::from_secs(2),
            )
            .expect("replace_all_with_hits_and_timeout should wait for slot");
            assert_eq!(replaced, 1);
            assert_eq!(out, expected);
        }));
    }

    for h in handles {
        h.join().expect("worker thread panicked");
    }
}

#[tokio::test]
async fn db_poison_recovery_restores_health_rate_limit_and_http_health() {
    let state = make_state();
    let app = build_app(state.clone());

    // 场景 1：持锁开启事务写入但未提交即 panic -> 锁毒化且连接残留未提交事务
    let state_for_panic = state.clone();
    let _ = std::thread::spawn(move || {
        let conn = state_for_panic.db.0.lock().unwrap();
        conn.execute_batch(
            "BEGIN IMMEDIATE; \
             INSERT INTO settings(key,value) VALUES('poison_uncommitted','dirty');",
        )
        .unwrap();
        panic!("simulate panic while holding db mutex with open tx");
    })
    .join();

    assert!(state.db.0.is_poisoned(), "mutex should be poisoned");

    // Db::health_check 经 lock_conn 自动 clear_poison + ROLLBACK 并恢复正常
    assert_eq!(state.db.health_check(), Ok(()));
    assert!(
        !state.db.0.is_poisoned(),
        "clear_poison 应清除毒化标志"
    );
    assert!(
        state.db.lock_conn().is_autocommit(),
        "残留未提交事务应已回滚，连接回到 autocommit"
    );
    assert_eq!(
        state.db.get_setting("poison_uncommitted"),
        Ok(None),
        "未提交的脏写入应已被 ROLLBACK"
    );
    assert_eq!(
        platform::rate_check_and_add(&state, "fix2f_poison", "k1", 2, 60),
        Ok(true)
    );

    let (status, _, raw) = send(&app, req(Method::GET, "/api/health", None, None, None)).await;
    assert_eq!(status, StatusCode::OK, "health body={raw}");
    let body: Value = serde_json::from_str(&raw).expect("health json");
    assert_eq!(body["status"], "ok");
    assert_eq!(body["db"], "ok");

    // 场景 2：再次毒化后直接走 HTTP GET /api/health，也应立即恢复返回 200
    let state_for_panic2 = state.clone();
    let _ = std::thread::spawn(move || {
        let _guard = state_for_panic2.db.0.lock().unwrap();
        panic!("simulate second panic while holding db mutex");
    })
    .join();

    assert!(state.db.0.is_poisoned(), "mutex should be poisoned again");
    let (status2, _, raw2) = send(&app, req(Method::GET, "/api/health", None, None, None)).await;
    assert_eq!(status2, StatusCode::OK, "direct HTTP health body={raw2}");
    let body2: Value = serde_json::from_str(&raw2).expect("health json 2");
    assert_eq!(body2["status"], "ok");
    assert_eq!(body2["db"], "ok");
    assert!(!state.db.0.is_poisoned(), "HTTP health 恢复后应已清除毒化标志");
    assert_eq!(
        platform::rate_check_and_add(&state, "fix2f_poison", "k2", 2, 60),
        Ok(true)
    );
}

#[tokio::test]
async fn db_poison_recovery_covers_inbox_and_events_routes() {
    // 第三轮交叉验证阻断 A：ensure_tables 等入口此前绕开 lock_conn，
    // 毒化后 /api/inbox、/api/events 仍会 500。补端到端断言防回归。
    let state = make_state();
    let app = build_app(state.clone());

    // 先登录拿 cookie，后续用 cookie 调路由（auth_middleware 也走 Db::lock）
    let (status, headers, raw) = send(
        &app,
        req(
            Method::POST,
            "/api/login",
            Some(format!(r#"{{"username":"admin","password":"{UI_PASS}"}}"#)),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "login body={raw}");
    let cookie = headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with("board_mgr_auth="))
        .expect("auth cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // 毒化：持锁 panic
    let st = state.clone();
    let _ = std::thread::spawn(move || {
        let _g = st.db.lock_conn();
        panic!("poison for route-level recovery test");
    })
    .join();
    assert!(state.db.0.is_poisoned(), "mutex should be poisoned");

    // 毒化后直接走各模块路由（原实现会 500）
    for uri in ["/api/inbox?page=1", "/api/events?page=1", "/api/numbers?page=1"] {
        let (st_code, _, body) = send(&app, req(Method::GET, uri, None, Some(&cookie), None)).await;
        assert_eq!(st_code, StatusCode::OK, "{uri} after poison body={body}");
    }
    assert!(!state.db.0.is_poisoned(), "路由恢复后应已清除毒化标志");
}
