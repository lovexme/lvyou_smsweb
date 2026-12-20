//! v5.5.8 B 路正确性缺陷回归测试：
//! 1. comm_routes Digest realm 不匹配时拒绝且不回送 Authorization 凭据；
//! 2. events_routes 负错误码（raw.code < 0）不再被归零误判为成功；
//! 3. events_routes 分页大页码 offset 饱和乘法不溢出；
//! 4. device_routes wifi_delete 回读未确认返回 502（不返回 200 假成功）。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::routing::get;
use axum::Router;
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::devices::NewDevice;
use lvyou_smsweb_rust::events_routes;
use lvyou_smsweb_rust::mock_device::{spawn_mock, MockConfig};
use lvyou_smsweb_rust::push::PushEvent;
use lvyou_smsweb_rust::{build_app, AppState};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-audit558b";
const T0: i64 = 1_767_100_000;

fn make_state() -> Arc<AppState> {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "lvyou-audit558b-test-{}-{n}",
        std::process::id()
    ));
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

async fn login(app: &Router) -> (String, String) {
    let body = json!({"username": "admin", "password": UI_PASS}).to_string();
    let (status, headers, raw) = send(
        app,
        req(Method::POST, "/api/login", Some(body), None, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "login body={raw}");
    let auth = cookie_pair(&headers, "board_mgr_auth").expect("auth cookie");
    let csrf_pair = cookie_pair(&headers, "board_mgr_csrf").expect("csrf cookie");
    let csrf = csrf_pair.split('=').nth(1).unwrap().to_string();
    (format!("{auth}; {csrf_pair}"), csrf)
}

async fn post_json(
    app: &Router,
    cookie: &str,
    csrf: &str,
    uri: &str,
    body: Value,
) -> (StatusCode, Value, String) {
    let (status, _, raw) = send(
        app,
        req(
            Method::POST,
            uri,
            Some(body.to_string()),
            Some(cookie),
            Some(csrf),
        ),
    )
    .await;
    let v = serde_json::from_str(&raw).unwrap_or(Value::Null);
    (status, v, raw)
}

async fn get_json(app: &Router, cookie: &str, uri: &str) -> (StatusCode, Value, String) {
    let (status, _, raw) = send(
        app,
        req(Method::GET, uri, None, Some(cookie), None),
    )
    .await;
    let v = serde_json::from_str(&raw).unwrap_or(Value::Null);
    (status, v, raw)
}

#[tokio::test]
async fn sms_rejects_mismatched_digest_realm_without_sending_credentials() {
    let total_reqs = Arc::new(AtomicUsize::new(0));
    let auth_reqs = Arc::new(AtomicUsize::new(0));
    let total_clone = total_reqs.clone();
    let auth_clone = auth_reqs.clone();

    let evil_app = Router::new().route(
        "/mgr",
        get(move |headers: HeaderMap| {
            let total = total_clone.clone();
            let auth = auth_clone.clone();
            async move {
                total.fetch_add(1, Ordering::SeqCst);
                if headers.contains_key(header::AUTHORIZATION) {
                    auth.fetch_add(1, Ordering::SeqCst);
                }
                (
                    StatusCode::UNAUTHORIZED,
                    [(
                        header::WWW_AUTHENTICATE,
                        "Digest realm=\"evil\", nonce=\"evilnonce123456\", qop=\"auth\", algorithm=MD5",
                    )],
                    "Unauthorized",
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind evil server");
    let evil_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, evil_app).await;
    });

    let state = make_state();
    let device_id = state
        .db
        .insert_device(&NewDevice {
            dev_id: "evilrealmdev".into(),
            grp: "auto".into(),
            ip: "127.0.0.1".into(),
            port: evil_addr.port() as i64,
            mac: "aa:bb:cc:dd:ee:91".into(),
            user: "admin".into(),
            passwd: "super-secret-password".into(),
            alias: "evil-realm".into(),
        })
        .expect("insert device");

    let app = build_app(state);
    let (cookie, csrf) = login(&app).await;

    let (status, v, raw) = post_json(
        &app,
        &cookie,
        &csrf,
        "/api/sms/send-direct",
        json!({
            "deviceId": device_id,
            "slot": 1,
            "phone": "13800138000",
            "content": "realm check",
            "client_request_id": "audit-558-b-realm-1"
        }),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_GATEWAY, "{raw}");
    assert_eq!(v["ok"], false, "{raw}");
    assert_eq!(v["status"], "failed", "{raw}");
    assert!(
        v["detail"].as_str().unwrap_or("").contains("认证失败"),
        "错误详情应提示设备认证失败: {raw}"
    );
    assert_eq!(
        total_reqs.load(Ordering::SeqCst),
        1,
        "realm 不匹配后不应发起第二次带凭据请求"
    );
    assert_eq!(
        auth_reqs.load(Ordering::SeqCst),
        0,
        "realm 不匹配绝不能回送 Authorization 凭据"
    );
}

#[tokio::test]
async fn events_negative_raw_code_not_coerced_to_zero() {
    let state = make_state();
    let device_id = state
        .db
        .insert_device(&NewDevice {
            dev_id: "dev-neg-code".into(),
            grp: "auto".into(),
            ip: "10.0.0.58".into(),
            port: 80,
            mac: "aa:bb:cc:dd:ee:58".into(),
            user: "admin".into(),
            passwd: "mock-pass".into(),
            alias: "neg-code-dev".into(),
        })
        .expect("insert device");
    let instance_id = state
        .db
        .get_device(device_id)
        .unwrap()
        .unwrap()
        .instance_id;

    let push = |ev: PushEvent| {
        events_routes::apply_call_push(&state, &ev).expect("apply_call_push");
    };
    let make_ev = |id: i64, msg_type: i64, sub_type: Option<i64>, ts: i64, raw: Value| PushEvent {
        id,
        msg_type,
        sub_type,
        code: None, // 刻意走 raw_code_i64 兜底路径
        device_id: Some(device_id),
        dev_id_text: "dev-neg-code".into(),
        dev_id: "dev-neg-code".into(),
        instance_id: instance_id.clone(),
        slot: Some(1),
        peer: String::new(),
        content: String::new(),
        summary: format!("msg {msg_type}"),
        parse_status: "ok".into(),
        source_ip: String::new(),
        raw,
        event_ts: ts,
        received_ts: ts,
    };

    // 1) 去电起呼 + 401 拨号应答 raw.code=-1（整数负码）-> 标记 failed
    push(make_ev(
        1,
        620,
        None,
        T0,
        json!({"devId": "dev-neg-code", "slot": 1, "telStartTs": T0}),
    ));
    push(make_ev(
        2,
        401,
        Some(23),
        T0 + 1,
        json!({"devId": "dev-neg-code", "slot": 1, "subType": 23, "code": -1}),
    ));

    // 2) 去电起呼 + 402 拨号应答 raw.code="-200"（字符串负码）-> 标记 failed
    push(make_ev(
        3,
        620,
        None,
        T0 + 1000,
        json!({"devId": "dev-neg-code", "slot": 1, "telStartTs": T0 + 1000}),
    ));
    push(make_ev(
        4,
        402,
        None,
        T0 + 1001,
        json!({"devId": "dev-neg-code", "slot": 1, "subType": 23, "code": "-200"}),
    ));

    // 3) 来电已接通 + 402 挂机应答 raw.code=-1 -> 不得被归零误判为挂机成功 ended
    push(make_ev(
        5,
        602,
        None,
        T0 + 2005,
        json!({
            "devId": "dev-neg-code",
            "slot": 1,
            "phNum": "10086",
            "telStartTs": T0 + 2000,
            "telConnectedTs": T0 + 2005
        }),
    ));
    push(make_ev(
        6,
        402,
        Some(24),
        T0 + 2010,
        json!({"devId": "dev-neg-code", "slot": 1, "subType": 24, "code": -1}),
    ));

    let states: Vec<(String, String)> = {
        let conn = state.db.0.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT direction, state FROM call_records ORDER BY id ASC")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(
        states,
        vec![
            ("outgoing".to_string(), "failed".to_string()),
            ("outgoing".to_string(), "failed".to_string()),
            ("incoming".to_string(), "answered".to_string()),
        ]
    );
}

#[tokio::test]
async fn events_and_calls_large_page_does_not_overflow() {
    let state = make_state();
    let app = build_app(state);
    let (cookie, _) = login(&app).await;

    for uri in [
        "/api/events?page=9223372036854775807&page_size=50",
        "/api/calls?page=9223372036854775807&page_size=50",
    ] {
        let (status, v, raw) = get_json(&app, &cookie, uri).await;
        assert_eq!(status, StatusCode::OK, "{uri} => {raw}");
        assert_eq!(v["items"], json!([]), "{uri} => {raw}");
    }
}

#[tokio::test]
async fn wifi_delete_unconfirmed_returns_502() {
    let (addr, mock) = spawn_mock(MockConfig::default()).await;
    let state = make_state();
    let device_id = state
        .db
        .insert_device(&NewDevice {
            dev_id: "mockdev558b".into(),
            grp: "auto".into(),
            ip: "127.0.0.1".into(),
            port: addr.port() as i64,
            mac: "aa:bb:cc:dd:ee:59".into(),
            user: "admin".into(),
            passwd: "mock-pass".into(),
            alias: "wifi-del-502".into(),
        })
        .expect("insert device");
    let instance_id = state
        .db
        .get_device(device_id)
        .unwrap()
        .unwrap()
        .instance_id;

    let app = build_app(state);
    let (cookie, csrf) = login(&app).await;
    let uri = format!("/api/devices/{device_id}/wifi/delete");

    // 回读仍存在目标 SSID -> 502 + ok:false + status:unconfirmed + detail/error 一致
    mock.set_wifi_store_val_override(Some(json!("[{\"ssid\":\"still_here\"}]")));
    let (status, v, raw) = post_json(
        &app,
        &cookie,
        &csrf,
        &uri,
        json!({
            "ssid": "still_here",
            "confirm": true,
            "expected_instance_id": instance_id
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{raw}");
    assert_eq!(v["ok"], false, "{raw}");
    assert_eq!(v["status"], "unconfirmed", "{raw}");
    assert_eq!(v["unconfirmed"], true, "{raw}");
    assert_eq!(v["verified"], false, "{raw}");
    assert_eq!(v["deviceId"], device_id, "{raw}");
    assert_eq!(v["ssid"], "still_here", "{raw}");
    assert!(
        v["detail"].as_str().is_some_and(|s| !s.is_empty()),
        "detail 应含未确认原因: {raw}"
    );
    assert_eq!(v["detail"], v["error"], "{raw}");

    // 清除覆盖后正常删除已存在的 mockwifi -> 200 + ok:true + verified:true
    mock.set_wifi_store_val_override(None);
    *mock.wifi_store.lock().unwrap() = vec![("mockwifi".into(), "mockpass123".into())];
    let (status, v, raw) = post_json(
        &app,
        &cookie,
        &csrf,
        &uri,
        json!({
            "ssid": "mockwifi",
            "confirm": true,
            "expected_instance_id": instance_id
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true, "{raw}");
    assert_eq!(v["status"], "ok", "{raw}");
    assert_eq!(v["verified"], true, "{raw}");
}
