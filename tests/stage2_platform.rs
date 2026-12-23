//! 阶段2 D路集成测试：审计写入/查询（user/ip、分页、过滤、未登录
//! 401）、限流并发不穿透、metrics 默认关闭/token 鉴权、health 形态、
//! login 限流原子预留语义（只计失败）、配置 Debug 脱敏。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Method, Request, StatusCode};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::devices::NewDevice;
use lvyou_smsweb_rust::platform::{rate_check_and_add, record_audit};
use lvyou_smsweb_rust::{build_app, AppState};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const PASS: &str = "Str0ng!pass";

fn test_state(metrics_token: Option<&str>) -> Arc<AppState> {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-stage2d-{}-{n}", std::process::id()));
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
    map.insert("BMUIPASS".to_string(), PASS.to_string());
    if let Some(t) = metrics_token {
        map.insert("BMMETRICS_TOKEN".to_string(), t.to_string());
    }
    let config = Config::from_map(&map).expect("config");
    AppState::new(config).expect("state")
}

fn req(method: Method, uri: &str, body: Option<String>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let mut request = builder
        .body(Body::from(body.unwrap_or_default()))
        .expect("request");
    request.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:12345".parse::<SocketAddr>().unwrap(),
    ));
    request
}

async fn send(
    app: &axum::Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, String) {
    let resp = app.clone().oneshot(request).await.expect("oneshot");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, headers, String::from_utf8_lossy(&bytes).to_string())
}

async fn login_cookie(app: &axum::Router) -> String {
    let body = serde_json::json!({"username": "admin", "password": PASS}).to_string();
    let (status, headers, resp) = send(app, req(Method::POST, "/api/login", Some(body))).await;
    assert_eq!(status, StatusCode::OK, "login body={resp}");
    headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|c| c.starts_with("board_mgr_auth="))
        .map(|c| c.split(';').next().unwrap_or("").to_string())
        .expect("auth cookie")
}

async fn get_authed(app: &axum::Router, uri: &str, cookie: &str) -> (StatusCode, String) {
    let mut request = req(Method::GET, uri, None);
    request
        .headers_mut()
        .insert(header::COOKIE, cookie.parse().unwrap());
    let (status, _, body) = send(app, request).await;
    (status, body)
}

#[tokio::test]
async fn audit_write_query_user_ip_and_unauth_401() {
    let state = test_state(None);
    let app = build_app(state.clone());

    // 未登录访问审计查询 -> 401（全局中间件）
    let (status, _, body) = send(&app, req(Method::GET, "/api/audit", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "body={body}");

    record_audit(&state, "restart", Some(7), "192.168.1.50", "ok");
    // detail 敏感键兜底脱敏
    record_audit(
        &state,
        "wifi_delete",
        Some(7),
        "192.168.1.50",
        "ssid=Home token=abc123",
    );

    let cookie = login_cookie(&app).await;
    let (status, body) = get_authed(&app, "/api/audit", &cookie).await;
    assert_eq!(status, StatusCode::OK, "body={body}");
    // login 本身也记审计，故 total >= 3；按 action 过滤精确定位
    let (status, body) = get_authed(&app, "/api/audit?action=restart", &cookie).await;
    assert_eq!(status, StatusCode::OK, "body={body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["total"], 1);
    let item = &v["items"][0];
    assert_eq!(item["action"], "restart");
    assert_eq!(item["user"], "admin", "user 必须非空（ui_user 语义）");
    assert_eq!(item["ip"], "192.168.1.50");
    assert_eq!(item["device_id"], 7);
    assert!(item["ts"].as_i64().unwrap() > 0);

    let (_, body) = get_authed(&app, "/api/audit?action=wifi_delete", &cookie).await;
    assert!(!body.contains("abc123"), "detail 必须脱敏: {body}");
    assert!(body.contains("token=***"), "body={body}");
}

#[tokio::test]
async fn audit_pagination_filter_and_legacy_user_backfill() {
    let state = test_state(None);
    let app = build_app(state.clone());
    for i in 0..5 {
        record_audit(&state, "ping", Some(1), "10.0.0.1", &format!("n={i}"));
    }
    record_audit(&state, "restart", Some(2), "10.0.0.1", "ok");
    // 存量直写行（阶段1 device_routes 路径，user 为空）查询时回填
    state
        .db
        .insert_audit("legacy_action", Some(3), "10.0.0.2", "ok")
        .unwrap();

    let cookie = login_cookie(&app).await;
    // 分页：page_size=2，第一页 2 条、pages 正确、新->旧
    let (_, body) = get_authed(&app, "/api/audit?action=ping&page=1&page_size=2", &cookie).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["total"], 5);
    assert_eq!(v["pages"], 3);
    assert_eq!(v["items"].as_array().unwrap().len(), 2);
    assert_eq!(v["items"][0]["detail"], "n=4");
    let (_, body) = get_authed(&app, "/api/audit?action=ping&page=3&page_size=2", &cookie).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    assert_eq!(v["items"][0]["detail"], "n=0");
    // page_size 上限钳制 200
    let (_, body) = get_authed(&app, "/api/audit?page_size=99999", &cookie).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["page_size"], 200);
    // device 过滤
    let (_, body) = get_authed(&app, "/api/audit?device_id=2", &cookie).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["total"], 1);
    assert_eq!(v["items"][0]["action"], "restart");
    // 存量行 user 回填非空
    let (_, body) = get_authed(&app, "/api/audit?action=legacy_action", &cookie).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["items"][0]["user"], "admin");
    // 非法参数 400 JSON detail，不 500
    let (status, body) = get_authed(&app, "/api/audit?page=abc", &cookie).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body={body}");
    assert!(body.contains("detail"), "body={body}");
}

#[test]
fn rate_concurrent_no_penetration() {
    let state = test_state(None);
    let limit = 5i64;
    let successes = std::thread::scope(|s| {
        let handles: Vec<_> = (0..32)
            .map(|_| {
                let state = state.clone();
                s.spawn(move || {
                    rate_check_and_add(&state, "test_scope", "same-key", limit, 60)
                        .expect("rate ok")
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|ok| *ok)
            .count()
    });
    assert_eq!(successes, limit as usize, "并发成功数必须恰为 limit");
    // 不同 key 不受影响
    assert!(rate_check_and_add(&state, "test_scope", "other-key", limit, 60).unwrap());
    // limit<=0 恒拒绝；period<=0 Err（fail-closed）
    assert!(!rate_check_and_add(&state, "test_scope", "k", 0, 60).unwrap());
    assert!(rate_check_and_add(&state, "test_scope", "k", 5, 0).is_err());
}

#[test]
fn rate_expired_rows_cleaned() {
    let state = test_state(None);
    // 直接塞过期行（2 小时前），窗口 60s 下不应占额度且被清理
    {
        let conn = state.db.0.lock().unwrap();
        let old = lvyou_smsweb_rust::db::now_ts() - 7200;
        for _ in 0..10 {
            conn.execute(
                "INSERT INTO rate_events(scope,rkey,ts) VALUES('exp_scope','k',?1)",
                rusqlite::params![old],
            )
            .unwrap();
        }
    }
    assert!(rate_check_and_add(&state, "exp_scope", "k", 1, 60).unwrap());
    let conn = state.db.0.lock().unwrap();
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM rate_events WHERE scope='exp_scope'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1, "过期行应被清理，只剩本次计数");
}

#[tokio::test]
async fn metrics_default_404_and_token_auth() {
    // 默认关闭：404（带任何 token 也 404）
    let state = test_state(None);
    let app = build_app(state);
    let (status, _, _) = send(&app, req(Method::GET, "/metrics", None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let mut request = req(Method::GET, "/metrics", None);
    request
        .headers_mut()
        .insert(header::AUTHORIZATION, "Bearer whatever".parse().unwrap());
    let (status, _, _) = send(&app, request).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 启用后：无 token 401 required / 错 token 401 invalid /
    // query token 不接受 / 正确 header 200 Prometheus 文本
    let state = test_state(Some("metrics-secret-token-0123456789"));
    let dev_id = state
        .db
        .insert_device(&NewDevice {
            ip: "192.168.1.99".into(),
            user: "admin".into(),
            passwd: "device-secret-pass".into(),
            ..Default::default()
        })
        .unwrap();
    state
        .db
        .touch_last_seen(dev_id, lvyou_smsweb_rust::db::now_ts())
        .unwrap();
    // A recently seen displaced endpoint is retained in total but never online.
    state.db.lock_conn().execute(
        "INSERT INTO devices(ip,lastSeen) VALUES(?1,?2)",
        rusqlite::params!["__stale_metrics_fixture", lvyou_smsweb_rust::db::now_ts()],
    ).unwrap();
    record_audit(&state, "restart", Some(dev_id), "10.0.0.1", "ok");
    let app = build_app(state);

    let (status, _, body) = send(&app, req(Method::GET, "/metrics", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("metrics token required"), "body={body}");

    let mut request = req(Method::GET, "/metrics", None);
    request
        .headers_mut()
        .insert(header::AUTHORIZATION, "Bearer wrong-token".parse().unwrap());
    let (status, _, body) = send(&app, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("metrics token invalid"), "body={body}");

    let (status, _, _) = send(
        &app,
        req(
            Method::GET,
            "/metrics?token=metrics-secret-token-0123456789",
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "query token 不得放行");

    let mut request = req(Method::GET, "/metrics", None);
    request.headers_mut().insert(
        header::AUTHORIZATION,
        "Bearer metrics-secret-token-0123456789".parse().unwrap(),
    );
    let (status, headers, body) = send(&app, request).await;
    assert_eq!(status, StatusCode::OK, "body={body}");
    assert!(headers
        .get(header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/plain"));
    for needle in [
        "bm_up 1",
        "bm_devices_total 2",
        "bm_devices_online 1",
        "bm_devices_offline 1",
        "bm_audit_events_total 1",
        "bm_login_failures_total{reason=\"bad_credentials\"}",
        "http_requests_total",
    ] {
        assert!(body.contains(needle), "缺 {needle}: {body}");
    }
    // 不泄漏设备 IP/凭据明细
    assert!(!body.contains("192.168.1.99"), "body={body}");
    assert!(!body.contains("device-secret-pass"), "body={body}");
}

#[tokio::test]
async fn health_shape_and_version_single_source() {
    let state = test_state(None);
    let app = build_app(state);
    let (status, _, body) = send(&app, req(Method::GET, "/api/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["status"], "ok");
    assert_eq!(v["db"], "ok");
    assert_eq!(v["version"], lvyou_smsweb_rust::routes::VERSION);
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"), "v5.1.1 起 health 返回完整版本");
    assert_eq!(v["message"], "Board LAN Hub API is running");
    assert!(v.get("db_error").is_none(), "不回显 db_error: {body}");
}

#[tokio::test]
async fn login_rate_limit_only_failures_and_audit() {
    let state = test_state(None);
    let app = build_app(state.clone());
    // 串行成功登录不计数：连登 6 次全 200（IP 上限 5 只计失败）
    for _ in 0..6 {
        let _ = login_cookie(&app).await;
    }
    // 连错 5 次 401，第 6 次（即便口令正确）429
    for i in 0..5 {
        let body = serde_json::json!({"username": "admin", "password": "wrong"}).to_string();
        let (status, _, _) = send(&app, req(Method::POST, "/api/login", Some(body))).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "第 {i} 次失败");
    }
    let body = serde_json::json!({"username": "admin", "password": PASS}).to_string();
    let (status, _, body) = send(&app, req(Method::POST, "/api/login", Some(body))).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "body={body}");
    assert!(body.contains("登录尝试过于频繁"), "body={body}");

    // Repeated blocked traffic is counted by metrics, not written per request.
    for _ in 0..20 {
        let body = serde_json::json!({"password": PASS}).to_string();
        assert_eq!(send(&app, req(Method::POST, "/api/login", Some(body))).await.0, StatusCode::TOO_MANY_REQUESTS);
    }
    assert_eq!(state.db.list_audit(100).unwrap().iter().filter(|e| e.action == "login_blocked").count(), 1);

    // 审计：login / login_fail / login_blocked 均落库，user/ip 非空
    let entries = state.db.list_audit(50).unwrap();
    for action in ["login", "login_fail", "login_blocked"] {
        assert!(
            entries
                .iter()
                .any(|e| e.action == action && e.ip == "127.0.0.1"),
            "缺审计 {action}: {:?}",
            entries.iter().map(|e| &e.action).collect::<Vec<_>>()
        );
    }
}

// An old client and a password-only client must never get separate failure buckets.
#[tokio::test]
async fn password_only_and_legacy_login_share_admin_rate_limit() {
    let state = test_state(None);
    let app = build_app(state.clone());
    for i in 0..10 {
        let payload = if i % 3 == 0 {
            serde_json::json!({"password":"wrong"})
        } else if i % 3 == 1 {
            serde_json::json!({"username":"admin","password":"wrong"})
        } else {
            serde_json::json!({"username":format!("different-{i}"),"password":"wrong"})
        };
        let mut request = req(Method::POST, "/api/login", Some(payload.to_string()));
        request.extensions_mut().insert(ConnectInfo(
            format!("192.0.2.{}:12345", i + 1).parse::<SocketAddr>().unwrap(),
        ));
        let (status, _, _) = send(&app, request).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let payload = serde_json::json!({"password":PASS}).to_string();
    let (status, headers, _) = send(&app, req(Method::POST, "/api/login", Some(payload))).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(headers.get(header::SET_COOKIE).is_none());
    let entries = state.db.list_audit(50).unwrap();
    assert!(entries.iter().any(|e| e.action == "login_blocked" && e.ip == "127.0.0.1"));
}

#[tokio::test]
async fn change_password_current_rate_limited() {
    let state = test_state(None);
    let app = build_app(state);
    // 登录拿 auth+csrf cookie
    let body = serde_json::json!({"username": "admin", "password": PASS}).to_string();
    let (status, headers, _) = send(&app, req(Method::POST, "/api/login", Some(body))).await;
    assert_eq!(status, StatusCode::OK);
    let cookie_of = |name: &str| {
        headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find(|c| c.starts_with(&format!("{name}=")))
            .map(|c| c.split(';').next().unwrap_or("").to_string())
            .unwrap()
    };
    let auth = cookie_of("board_mgr_auth");
    let csrf = cookie_of("board_mgr_csrf");
    let csrf_value = csrf.split('=').nth(1).unwrap().to_string();
    for i in 0..5 {
        let body = serde_json::json!({
            "current_password": "wrong-current",
            "new_password": "N3w!password"
        })
        .to_string();
        let mut request = req(Method::POST, "/api/change-password", Some(body));
        request
            .headers_mut()
            .insert(header::COOKIE, format!("{auth}; {csrf}").parse().unwrap());
        request
            .headers_mut()
            .insert("x-csrf-token", csrf_value.parse().unwrap());
        let (status, _, _) = send(&app, request).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "第 {i} 次错当前口令");
    }
    // 第 6 次即便当前口令正确也 429
    let body = serde_json::json!({
        "current_password": PASS,
        "new_password": "N3w!password"
    })
    .to_string();
    let mut request = req(Method::POST, "/api/change-password", Some(body));
    request
        .headers_mut()
        .insert(header::COOKIE, format!("{auth}; {csrf}").parse().unwrap());
    request
        .headers_mut()
        .insert("x-csrf-token", csrf_value.parse().unwrap());
    let (status, _, body) = send(&app, request).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "body={body}");
}

#[test]
fn config_metrics_token_and_debug_redaction() {
    let mut map = HashMap::new();
    map.insert("BMUIPASS".to_string(), "super-secret-pass".to_string());
    map.insert(
        "BMMETRICS_TOKEN".to_string(),
        "  metrics-secret-token  ".to_string(),
    );
    let cfg = Config::from_map(&map).unwrap();
    assert_eq!(cfg.metrics_token, "metrics-secret-token");
    let dbg = format!("{cfg:?}");
    assert!(!dbg.contains("super-secret-pass"), "Debug 泄漏口令: {dbg}");
    assert!(
        !dbg.contains("metrics-secret-token"),
        "Debug 泄漏 token: {dbg}"
    );
    // 未设置默认空 = 关闭，且旧 map 兼容
    let cfg2 = Config::from_map(&HashMap::new()).unwrap();
    assert_eq!(cfg2.metrics_token, "");
}
