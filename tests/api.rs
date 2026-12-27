//! 阶段0集成测试：健康检查、未登录拒绝、默认口令拒绝、SPA fallback、
//! API 404、登录成功/失败、CSRF 拒绝、改密生效、特殊字符口令、
//! 配置文件字面解析（不注入）。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Method, Request, StatusCode};

use lvyou_smsweb_rust::config::{parse_config_text, Config};
use lvyou_smsweb_rust::{build_app, AppState};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn test_state(password: &str) -> std::sync::Arc<AppState> {
    test_state_with(password, &[])
}

fn test_state_with(password: &str, extra: &[(&str, &str)]) -> std::sync::Arc<AppState> {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-rust-test-{}-{n}", std::process::id()));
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
    map.insert("BMUIPASS".to_string(), password.to_string());
    for (key, value) in extra {
        map.insert((*key).to_string(), (*value).to_string());
    }
    let config = Config::from_map(&map).expect("config");
    AppState::new(config).expect("state")
}

fn test_app(password: &str) -> axum::Router {
    build_app(test_state(password))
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

fn cookie_pair(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|c| c.starts_with(&format!("{name}=")))
        .map(|c| c.split(';').next().unwrap_or("").to_string())
}

async fn login(app: &axum::Router, password: &str) -> (StatusCode, axum::http::HeaderMap, String) {
    let body = serde_json::json!({"username": "admin", "password": password}).to_string();
    send(app, req(Method::POST, "/api/login", Some(body))).await
}

#[tokio::test]
async fn health_ok() {
    let app = test_app("Str0ng!pass");
    let (status, _, body) = send(&app, req(Method::GET, "/api/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["status"], "ok");
    assert_eq!(v["db"], "ok");
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(v["message"], "Board LAN Hub API is running");
}

#[tokio::test]
async fn unauthenticated_rejected() {
    let app = test_app("Str0ng!pass");
    let (status, _, body) = send(&app, req(Method::GET, "/api/me", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("未登录"), "body={body}");
}

#[test]
fn default_password_refused() {
    let mut map = HashMap::new();
    map.insert("BMUIPASS".to_string(), "admin".to_string());
    let cfg = Config::from_map(&map).unwrap();
    let err = cfg.validate_initial_password().unwrap_err().to_string();
    assert!(err.contains("默认口令"), "err={err}");
    // 未设置同样拒绝
    let cfg2 = Config::from_map(&HashMap::new()).unwrap();
    assert!(cfg2.validate_initial_password().is_err());
    // AppState 初始化路径同样拒绝（admin/admin 不可启动）
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-rust-test-{}-def{n}", std::process::id()));
    let mut map3 = HashMap::new();
    map3.insert(
        "BMDB".to_string(),
        dir.join("data.db").to_string_lossy().to_string(),
    );
    map3.insert("BMUIPASS".to_string(), "admin".to_string());
    let cfg3 = Config::from_map(&map3).unwrap();
    assert!(AppState::new(cfg3).is_err());
}

#[tokio::test]
async fn spa_fallback_and_api_404() {
    let app = test_app("Str0ng!pass");
    let (status, headers, body) = send(&app, req(Method::GET, "/dashboard", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers
        .get(header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/html"));
    assert!(body.contains("Board LAN Hub"), "body={body}");

    let (status, _, _body) = send(&app, req(Method::GET, "/api/nope", None)).await;
    // 未登录先被鉴权挡（401）；登录后未知 API 必须是 JSON 404 不假成功
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (_, headers, _) = login(&app, "Str0ng!pass").await;
    let auth = cookie_pair(&headers, "board_mgr_auth").unwrap();
    let mut request = req(Method::GET, "/api/nope", None);
    request
        .headers_mut()
        .insert(header::COOKIE, auth.parse().unwrap());
    let (status, _, body) = send(&app, request).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(v.get("detail").is_some(), "body={body}");
    assert_ne!(v["ok"], true);
}

#[tokio::test]
async fn login_success_failure_and_me_logout() {
    let app = test_app("Str0ng!pass");
    let (status, _, body) = login(&app, "wrong-password").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("用户名或密码错误"));

    let (status, headers, body) = login(&app, "Str0ng!pass").await;
    assert_eq!(status, StatusCode::OK, "body={body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["username"], "admin");
    assert_eq!(v["expiresIn"], 7200);
    let auth_cookie = headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|c| c.to_str().ok())
        .find(|c| c.starts_with("board_mgr_auth="))
        .expect("auth cookie")
        .to_string();
    assert!(auth_cookie.contains("HttpOnly"), "{auth_cookie}");
    let auth = cookie_pair(&headers, "board_mgr_auth").unwrap();
    let csrf = cookie_pair(&headers, "board_mgr_csrf").unwrap();
    let csrf_value = csrf.split('=').nth(1).unwrap().to_string();

    let mut request = req(Method::GET, "/api/me", None);
    request
        .headers_mut()
        .insert(header::COOKIE, format!("{auth}; {csrf}").parse().unwrap());
    let (status, _, body) = send(&app, request).await;
    assert_eq!(status, StatusCode::OK, "body={body}");
    assert!(body.contains("\"username\":\"admin\""));

    // 登出需 CSRF（cookie 鉴权 + POST）；带上后成功，随后 /api/me 401
    let mut request = req(Method::POST, "/api/logout", Some("{}".to_string()));
    request
        .headers_mut()
        .insert(header::COOKIE, format!("{auth}; {csrf}").parse().unwrap());
    request
        .headers_mut()
        .insert("x-csrf-token", csrf_value.parse().unwrap());
    let (status, _, _) = send(&app, request).await;
    assert_eq!(status, StatusCode::OK);

    let mut request = req(Method::GET, "/api/me", None);
    request
        .headers_mut()
        .insert(header::COOKIE, auth.parse().unwrap());
    let (status, _, _) = send(&app, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn custom_cookie_name_negotiates_login_me_and_logout() {
    let state = test_state_with("Str0ng!pass", &[("BMAUTHCOOKIE", "custom-auth"), ("BMCSRFCOOKIE", "csrf.+_fixture")]);
    let app = build_app(state.clone());
    let (status, headers, body) = login(&app, "Str0ng!pass").await;
    assert_eq!(status, StatusCode::OK);
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["csrf_cookie_name"], "csrf.+_fixture");
    assert_eq!(headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    let auth = cookie_pair(&headers, "custom-auth").unwrap();
    let csrf = cookie_pair(&headers, "csrf.+_fixture").unwrap();
    let mut me = req(Method::GET, "/api/me", None);
    me.headers_mut().insert(header::COOKIE, auth.parse().unwrap());
    let (status, headers, body) = send(&app, me).await;
    assert_eq!(status, StatusCode::OK);
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["csrf_cookie_name"], "csrf.+_fixture");
    assert_eq!(headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    let logout = |with_csrf| {
        let mut request = req(Method::POST, "/api/logout", None);
        request.headers_mut().insert(header::COOKIE, format!("{auth}; {csrf}").parse().unwrap());
        if with_csrf {
            request.headers_mut().insert("x-csrf-token", csrf.split_once('=').unwrap().1.parse().unwrap());
        }
        request
    };
    assert_eq!(send(&app, logout(false)).await.0, StatusCode::FORBIDDEN);
    state.db.lock_conn().execute_batch(
        "CREATE TRIGGER fail_revoke BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT,'fixture'); END;"
    ).unwrap();
    let (status, headers, _) = send(&app, logout(true)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(headers.get(header::SET_COOKIE).is_none());
    state.db.lock_conn().execute_batch("DROP TRIGGER fail_revoke").unwrap();
    let (status, headers, _) = send(&app, logout(true)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cookie_pair(&headers, "custom-auth").unwrap(), "custom-auth=");
    assert_eq!(cookie_pair(&headers, "csrf.+_fixture").unwrap(), "csrf.+_fixture=");
    let mut me = req(Method::GET, "/api/me", None);
    me.headers_mut().insert(header::COOKIE, auth.parse().unwrap());
    assert_eq!(send(&app, me).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn password_only_login_and_legacy_username_validation() {
    let app = test_app("  strong-ui-pass!  ");
    let payloads = [
        (serde_json::json!({"password":"  strong-ui-pass!  "}), StatusCode::OK),
        (serde_json::json!({"username":"admin","password":"  strong-ui-pass!  "}), StatusCode::OK),
        (serde_json::json!({"password":"strong-ui-pass!"}), StatusCode::UNAUTHORIZED),
        (serde_json::json!({"username":"not-admin","password":"  strong-ui-pass!  "}), StatusCode::UNAUTHORIZED),
        (serde_json::json!({"username":"","password":"  strong-ui-pass!  "}), StatusCode::UNAUTHORIZED),
        (serde_json::json!({"username":null,"password":"  strong-ui-pass!  "}), StatusCode::BAD_REQUEST),
        (serde_json::json!({"password":null}), StatusCode::BAD_REQUEST),
    ];
    for (payload, expected) in payloads {
        let (status, headers, body) = send(&app, req(Method::POST, "/api/login", Some(payload.to_string()))).await;
        assert_eq!(status, expected, "body={body}");
        if expected == StatusCode::OK {
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(v["username"], "admin");
            assert!(cookie_pair(&headers, "board_mgr_auth").is_some());
            assert!(cookie_pair(&headers, "board_mgr_csrf").is_some());
        } else {
            assert!(cookie_pair(&headers, "board_mgr_auth").is_none());
        }
    }
}

#[tokio::test]
async fn csrf_rejected_without_header() {
    let app = test_app("Str0ng!pass");
    let (_, headers, _) = login(&app, "Str0ng!pass").await;
    let auth = cookie_pair(&headers, "board_mgr_auth").unwrap();
    // cookie 鉴权的写请求缺 X-CSRF-Token -> 403
    let body = serde_json::json!({
        "current_password": "Str0ng!pass",
        "new_password": "N3w!password"
    })
    .to_string();
    let mut request = req(Method::POST, "/api/change-password", Some(body));
    request
        .headers_mut()
        .insert(header::COOKIE, auth.parse().unwrap());
    let (status, _, body) = send(&app, request).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "body={body}");
    assert!(body.contains("CSRF"));
}

#[tokio::test]
async fn change_password_takes_effect_and_revokes_sessions() {
    let app = test_app("Str0ng!pass");
    let (_, headers, _) = login(&app, "Str0ng!pass").await;
    let auth = cookie_pair(&headers, "board_mgr_auth").unwrap();
    let csrf = cookie_pair(&headers, "board_mgr_csrf").unwrap();
    let csrf_value = csrf.split('=').nth(1).unwrap().to_string();

    let body = serde_json::json!({
        "current_password": "Str0ng!pass",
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
    assert_eq!(status, StatusCode::OK, "body={body}");

    // 旧会话被吊销
    let mut request = req(Method::GET, "/api/me", None);
    request
        .headers_mut()
        .insert(header::COOKIE, auth.parse().unwrap());
    let (status, _, _) = send(&app, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 旧口令失效、新口令生效
    let (status, _, _) = login(&app, "Str0ng!pass").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = login(&app, "N3w!password").await;
    assert_eq!(status, StatusCode::OK);
}

fn rotate_request(headers: &axum::http::HeaderMap, current: &str, new: &str) -> Request<Body> {
    let auth = cookie_pair(headers, "board_mgr_auth").unwrap();
    let csrf = cookie_pair(headers, "board_mgr_csrf").unwrap();
    let mut request = req(Method::POST, "/api/change-password", Some(
        serde_json::json!({"current_password":current,"new_password":new}).to_string()
    ));
    request.headers_mut().insert(header::COOKIE, format!("{auth}; {csrf}").parse().unwrap());
    request.headers_mut().insert("x-csrf-token", csrf.split_once('=').unwrap().1.parse().unwrap());
    request
}

async fn session_status(app: &axum::Router, headers: &axum::http::HeaderMap) -> StatusCode {
    let mut request = req(Method::GET, "/api/me", None);
    request.headers_mut().insert(header::COOKIE, cookie_pair(headers, "board_mgr_auth").unwrap().parse().unwrap());
    send(app, request).await.0
}

#[tokio::test]
async fn change_password_transaction_rolls_back_on_session_revoke_failure() {
    use lvyou_smsweb_rust::auth::{SETTING_PASSWORD_HASH, SETTING_CSRF_SECRET};
    let old = "old-ui-password!";
    let new = "new-ui-password!";
    let state = test_state(old);
    let app = build_app(state.clone());
    let (_, headers, _) = login(&app, old).await;
    let hash = state.db.get_setting(SETTING_PASSWORD_HASH).unwrap();
    let secret = state.db.get_setting(SETTING_CSRF_SECRET).unwrap();
    state.db.lock_conn().execute_batch(
        "CREATE TRIGGER fail_revoke BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT,'fixture'); END;"
    ).unwrap();
    let (status, response_headers, _) = send(&app, rotate_request(&headers, old, new)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(response_headers.get(header::SET_COOKIE).is_none());
    assert_eq!(state.db.get_setting(SETTING_PASSWORD_HASH).unwrap(), hash);
    assert_eq!(state.db.get_setting(SETTING_CSRF_SECRET).unwrap(), secret);
    assert_eq!(session_status(&app, &headers).await, StatusCode::OK);
    state.db.lock_conn().execute_batch("DROP TRIGGER fail_revoke").unwrap();
    assert_eq!(login(&app, old).await.0, StatusCode::OK);
    assert_eq!(login(&app, new).await.0, StatusCode::UNAUTHORIZED);
    // Old session and its CSRF still work after the failed transaction.
    assert_eq!(send(&app, rotate_request(&headers, old, new)).await.0, StatusCode::OK);
    assert_eq!(session_status(&app, &headers).await, StatusCode::UNAUTHORIZED);
    assert_eq!(login(&app, old).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(login(&app, new).await.0, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_rotation_and_old_password_login_never_leave_stale_sessions() {
    let old = "old-ui-password!";
    let new1 = "new-ui-password-one!";
    let new2 = "new-ui-password-two!";
    let app = test_app(old);
    let (_, headers, _) = login(&app, old).await;
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(3));
    let spawn_rotate = |new: &'static str| {
        let (app, request, barrier) = (app.clone(), rotate_request(&headers, old, new), barrier.clone());
        tokio::spawn(async move { barrier.wait().await; send(&app, request).await.0 })
    };
    let a = spawn_rotate(new1);
    let b = spawn_rotate(new2);
    let c = {
        let (app, barrier) = (app.clone(), barrier.clone());
        tokio::spawn(async move {
            barrier.wait().await;
            send(&app, req(Method::POST, "/api/login", Some(serde_json::json!({"password":old}).to_string()))).await
        })
    };
    let (a,b,c) = tokio::join!(a,b,c);
    let (a,b,(status, issued, _)) = (a.unwrap(),b.unwrap(),c.unwrap());
    let (winner, loser, rejected) = if a == StatusCode::OK { (new1,new2,b) } else { assert_eq!(b,StatusCode::OK); (new2,new1,a) };
    assert!(matches!(rejected, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::CONFLICT));
    if status == StatusCode::OK {
        assert_eq!(session_status(&app, &issued).await, StatusCode::UNAUTHORIZED);
    } else {
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(issued.get(header::SET_COOKIE).is_none());
    }
    assert_eq!(session_status(&app, &headers).await, StatusCode::UNAUTHORIZED);
    assert_eq!(login(&app, winner).await.0, StatusCode::OK);
    assert_eq!(login(&app, loser).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn password_change_rejects_whitespace_short_unicode_and_placeholders() {
    let old = "old-ui-password!";
    let app = test_app(old);
    let (_, headers, _) = login(&app, old).await;
    for invalid in ["        ", "🔑🔑", "CHANGE_ME_STRONG_PASSWORD", " admin   "] {
        assert_eq!(send(&app, rotate_request(&headers,old,invalid)).await.0,StatusCode::BAD_REQUEST);
        assert_eq!(session_status(&app,&headers).await,StatusCode::OK);
    }
}

#[tokio::test]
async fn special_char_password_and_config_literal_parse() {
    // 含 shell 特殊字符的口令：字面保留、不注入、可登录
    let tricky = "a$b\"';rm -rf / #&| `id` $(whoami)";
    let app = test_app(tricky);
    let (status, _, body) = login(&app, tricky).await;
    assert_eq!(status, StatusCode::OK, "body={body}");

    let text = "# comment\nBMUIPASS=a$b\"';rm -rf / #&| `id`\nBMUIUSER=admin\n";
    let map = parse_config_text(text);
    assert_eq!(map["BMUIPASS"], "a$b\"';rm -rf / #&| `id`");
}

#[tokio::test]
async fn malformed_login_body_400_not_500() {
    let app = test_app("Str0ng!pass");
    let (status, _, body) = send(
        &app,
        req(Method::POST, "/api/login", Some("not-json".to_string())),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("请求体格式错误"));
    // 非字符串字段同样 400（原版可 500，P1）
    let (status, _, _) = send(
        &app,
        req(
            Method::POST,
            "/api/login",
            Some(r#"{"username":123,"password":true}"#.to_string()),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn probe_policy_settings_follow_deploy_can_override_disable_and_restore() {
    use serde_json::{json, Value};
    let app = test_app("Str0ng!pass");
    let (status, headers, _) = login(&app, "Str0ng!pass").await;
    assert_eq!(status, StatusCode::OK);
    let auth = cookie_pair(&headers, "board_mgr_auth").unwrap();
    let csrf = cookie_pair(&headers, "board_mgr_csrf").unwrap();
    let value = csrf.split_once('=').unwrap().1;
    let cookie = format!("{auth}; {csrf}");
    let endpoint = "/api/probe-policy";
    let request = |change: Option<Value>| {
        let mut q = req(
            if change.is_some() {
                Method::POST
            } else {
                Method::GET
            },
            endpoint,
            change.map(|body| body.to_string()),
        );
        q.headers_mut()
            .insert(header::COOKIE, cookie.parse().unwrap());
        q.headers_mut()
            .insert("X-CSRF-Token", value.parse().unwrap());
        q
    };
    let (status, _, body) = send(&app, request(None)).await;
    assert_eq!(status, StatusCode::OK);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["saved_interval_seconds"], Value::Null);
    assert_eq!(v["effective_interval_seconds"], 2400);
    assert_eq!(v["offline_window_seconds"], 2700);
    for (seconds, expected) in [
        (600, StatusCode::OK),
        (2700, StatusCode::BAD_REQUEST),
        (0, StatusCode::OK),
    ] {
        let (status, _, body) = send(
            &app,
            request(Some(json!({
                "mode": "custom", "interval_seconds": seconds
            }))),
        )
        .await;
        assert_eq!(status, expected, "{body}");
        if status == StatusCode::OK {
            let (_, _, body) = send(&app, request(None)).await;
            let v: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(v["effective_interval_seconds"], seconds);
            assert_eq!(v["override_applied"], true);
        }
    }
    let (status, _, body) = send(&app, request(Some(json!({"mode": "deployment"})))).await;
    assert_eq!(status, StatusCode::OK);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["saved_interval_seconds"], Value::Null);
    assert_eq!(v["effective_interval_seconds"], 2400);
}

#[tokio::test]
async fn deployment_diagnostics_require_login_and_expose_no_secrets() {
    let password = "local-only-deployment-fixture";
    let app = test_app(password);
    let (status, _, public) = send(&app, req(Method::GET, "/api/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!public.contains("network") && !public.contains("mount"));
    let (status, _, _) = send(&app, req(Method::GET, "/api/deployment", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (_, headers, _) = login(&app, password).await;
    let auth = cookie_pair(&headers, "board_mgr_auth").unwrap();
    let mut request = req(Method::GET, "/api/deployment", None);
    request
        .headers_mut()
        .insert(header::COOKIE, auth.parse().unwrap());
    let (status, _, body) = send(&app, request).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!body.contains(password) && !body.contains("data.db") && !body.contains("BMUIPASS"));
    let data: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(data["checks"]["dbWritable"], true);
    assert!(data["network"]["interfaces"].is_array());
    assert!(data["network"]["choices"].is_array());
    assert!(data["network"]["mode"].is_string());
    assert!(data["checks"]["ipv6Listening"].is_null());
}

#[tokio::test]
async fn unauthenticated_logout_does_not_amplify_audit_and_guarded_logout_revokes_only_original_session() {
    let state = test_state("Str0ng!pass");
    let app = build_app(state.clone());
    let count_logout = || state.db.lock_conn().query_row(
        "SELECT COUNT(*) FROM audit_log WHERE action='logout'", [], |r| r.get::<_, i64>(0),
    ).unwrap();
    let baseline = count_logout();
    for _ in 0..20 {
        let (status, headers, _) = send(&app, req(Method::POST, "/api/logout", None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cookie_pair(&headers, "board_mgr_auth").unwrap(), "board_mgr_auth=");
    }
    assert_eq!(count_logout(), baseline);

    let (status, cookies_a, body_a) = login(&app, "Str0ng!pass").await;
    assert_eq!(status, StatusCode::OK);
    let a: serde_json::Value = serde_json::from_str(&body_a).unwrap();
    let generation_a = a["session_generation"].as_str().unwrap();
    let (status, cookies_b, body_b) = login(&app, "Str0ng!pass").await;
    assert_eq!(status, StatusCode::OK);
    let b: serde_json::Value = serde_json::from_str(&body_b).unwrap();
    let generation_b = b["session_generation"].as_str().unwrap();
    assert_ne!(generation_a, generation_b);
    let request = |cookies: &axum::http::HeaderMap, generation: &str, csrf_ok: bool| {
        let mut r = req(Method::POST, "/api/logout", None);
        let auth = cookie_pair(cookies, "board_mgr_auth").unwrap();
        let csrf = cookie_pair(cookies, "board_mgr_csrf").unwrap();
        r.headers_mut().insert(header::COOKIE, format!("{auth}; {csrf}").parse().unwrap());
        r.headers_mut().insert("x-session-generation", generation.parse().unwrap());
        if csrf_ok { r.headers_mut().insert("x-csrf-token", csrf.split_once('=').unwrap().1.parse().unwrap()); }
        r
    };
    let me = |cookies: &axum::http::HeaderMap| {
        let mut r = req(Method::GET, "/api/me", None);
        r.headers_mut().insert(header::COOKIE, cookie_pair(cookies, "board_mgr_auth").unwrap().parse().unwrap());
        r
    };
    // A stale retry hits B's shared browser cookie, not its original cookie.
    let (status, headers, _) = send(&app, request(&cookies_b, generation_a, true)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(headers.get(header::SET_COOKIE).is_none());
    assert_eq!(count_logout(), baseline);
    assert_eq!(send(&app, me(&cookies_b)).await.0, StatusCode::OK);
    assert_eq!(send(&app, request(&cookies_a, generation_a, false)).await.0, StatusCode::FORBIDDEN);
    // Actual original-session logout: durable revocation without late cookie
    // clearing headers that could erase B's new cookie.
    let (status, headers, _) = send(&app, request(&cookies_a, generation_a, true)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers.get(header::SET_COOKIE).is_none());
    assert_eq!(count_logout(), baseline + 1);
    assert_eq!(send(&app, me(&cookies_a)).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(send(&app, me(&cookies_b)).await.0, StatusCode::OK);
    let (status, _, _) = send(&app, request(&cookies_a, generation_a, true)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(count_logout(), baseline + 1);
}

#[tokio::test]
async fn authenticated_lists_reject_invalid_filters_and_revoked_sessions() {
    let state = test_state("Str0ng!pass");
    let app = build_app(state.clone());
    let (_, headers, _) = login(&app, "Str0ng!pass").await;
    let cookie = cookie_pair(&headers, "board_mgr_auth").unwrap();
    let get = |uri: &str| {
        let mut request = req(Method::GET, uri, None);
        request.headers_mut().insert(header::COOKIE, cookie.parse().unwrap());
        request
    };
    for route in ["inbox", "sms/sent", "events", "calls", "audit"] {
        for query in ["page=abc", "page=0", "page_size=-1", "page_size=1.5", "device_id=0", "device_id=-4"] {
            let uri = format!("/api/{route}?{query}");
            let (status, _, body) = send(&app, get(&uri)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
            assert!(serde_json::from_str::<serde_json::Value>(&body).unwrap()["detail"].is_string());
        }
        let query = if route == "audit" { "action" } else { "q" };
        let limit = if route == "audit" { 64 } else { 500 };
        for (length, expected) in [(limit, StatusCode::OK), (limit + 1, StatusCode::BAD_REQUEST)] {
            let uri = format!("/api/{route}?{query}={}", "x".repeat(length));
            assert_eq!(send(&app, get(&uri)).await.0, expected, "{route}");
        }
        let uri = format!("/api/{route}?page=9223372036854775807&page_size=20");
        let (status, _, body) = send(&app, get(&uri)).await;
        assert_eq!(status, StatusCode::OK, "{route}: {body}");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&body).unwrap()["items"], serde_json::json!([]));
    }
    assert_eq!(send(&app, get("/api/inbox?unread=maybe")).await.0, StatusCode::BAD_REQUEST);
    state.db.delete_all_sessions().unwrap();
    for route in ["devices", "numbers", "inbox", "sms/sent", "events", "calls", "audit", "me"] {
        assert_eq!(send(&app, get(&format!("/api/{route}"))).await.0, StatusCode::UNAUTHORIZED);
    }
    for route in ["config/backups/restore", "inbox/read-matching", "change-password"] {
        let mut request = req(Method::POST, &format!("/api/{route}"), Some("{}".into()));
        request.headers_mut().insert(header::COOKIE, cookie.parse().unwrap());
        assert_eq!(send(&app, request).await.0, StatusCode::UNAUTHORIZED);
    }
}
