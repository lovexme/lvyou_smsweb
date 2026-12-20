//! v5.1.1 集成接线回归：挂机受理语义 / 日志末尾 / WiFi 删除回读。
//! 阶段1 B路集成测试：Top5 路由 + 设备基础数据层。
//! spawn_mock（A路假设备）+ 临时 DB + BMDEVALLOWLOOPBACK 语义
//! （Config::from_map 注入 dev_allow_loopback=true、强口令、临时 db_path）。
//! mock 凭据默认 user=admin password=mock-pass token=mock-token；
//! 设备行只存 user/passwd，token 由 ctrl 层抓取（不预置，测真实链路）。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Method, Request, StatusCode};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::devices::NewDevice;
use lvyou_smsweb_rust::mock_device::{spawn_mock, MockConfig, MockHandle};
use lvyou_smsweb_rust::{build_app, AppState};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-top5";

struct Fixture {
    app: axum::Router,
    state: std::sync::Arc<AppState>,
    mock: MockHandle,
    device_id: i64,
    cookie: String,
    csrf: String,
}

async fn fixture() -> Fixture {
    let (addr, mock) = spawn_mock(MockConfig::default()).await;
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-top5-test-{}-{n}", std::process::id()));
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
    // BMDEVALLOWLOOPBACK 语义：仅开发/mock 放行回环设备地址
    map.insert("BMDEVALLOWLOOPBACK".to_string(), "1".to_string());
    map.insert("BMCTRLTIMEOUTMS".to_string(), "3000".to_string());
    let config = Config::from_map(&map).expect("config");
    assert!(config.dev_allow_loopback);
    let state = AppState::new(config).expect("state");
    let device_id = state
        .db
        .insert_device(&NewDevice {
            dev_id: "mockdev00001".into(),
            grp: "auto".into(),
            ip: "127.0.0.1".into(),
            port: addr.port() as i64,
            mac: "aa:bb:cc:dd:ee:ff".into(),
            user: "admin".into(),
            passwd: "mock-pass".into(),
            alias: "mock-device".into(),
        })
        .expect("insert mock device");
    let app = build_app(state.clone());
    // 登录拿 cookie + csrf
    let body = serde_json::json!({"username": "admin", "password": UI_PASS}).to_string();
    let (status, headers, resp) = send(
        &app,
        req(Method::POST, "/api/login", Some(body), None, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "login body={resp}");
    let auth = cookie_pair(&headers, "board_mgr_auth").expect("auth cookie");
    let csrf_pair = cookie_pair(&headers, "board_mgr_csrf").expect("csrf cookie");
    let csrf = csrf_pair.split('=').nth(1).unwrap().to_string();
    Fixture {
        app,
        state,
        mock,
        device_id,
        cookie: format!("{auth}; {csrf_pair}"),
        csrf,
    }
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

#[allow(dead_code)]
impl Fixture {
    async fn get(&self, uri: &str) -> (StatusCode, serde_json::Value, String) {
        let (status, _, body) = send(
            &self.app,
            req(Method::GET, uri, None, Some(&self.cookie), None),
        )
        .await;
        let v = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
        (status, v, body)
    }

    async fn post(
        &self,
        uri: &str,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value, String) {
        let (status, _, raw) = send(
            &self.app,
            req(
                Method::POST,
                uri,
                Some(body.to_string()),
                Some(&self.cookie),
                Some(&self.csrf),
            ),
        )
        .await;
        let v = serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null);
        (status, v, raw)
    }

    fn mock_cmds(&self) -> Vec<String> {
        self.mock
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| format!("{} {}?{}", r.method, r.path, r.query))
            .collect()
    }

    fn mock_received_cmd(&self, cmd: &str) -> bool {
        self.mock_cmds()
            .iter()
            .any(|r| r.contains(&format!("cmd={cmd}")))
    }
}

#[tokio::test]
async fn v511_hangup_accepted_not_completed() {
    let fx = fixture().await;
    fx.mock.inject_call_response("telhangup", 401, 0);
    let (status, v, raw) = fx
        .post(
            "/api/tel/hangup",
            serde_json::json!({"deviceId": fx.device_id, "slot": 2}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["status"], "accepted", "{raw}");
    assert_eq!(v["device_type"], 401, "{raw}");
    assert_eq!(v["slot"], 2, "{raw}");
    assert!(v["message"].as_str().unwrap().contains("等待确认"), "{raw}");
}

#[tokio::test]
async fn v511_http_log_end_no_record() {
    let fx = fixture().await;
    let (status, v, raw) = fx
        .get(&format!("/api/devices/{}/http-log/5?kind=ok", fx.device_id))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["no_record"], true, "{raw}");
}

#[tokio::test]
async fn v511_wifi_delete_readback_verified() {
    let fx = fixture().await;
    let instance = fx.state.db.get_device(fx.device_id).unwrap().unwrap().instance_id;
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{}/wifi/delete", fx.device_id),
            serde_json::json!({"ssid": "mockwifi", "confirm": true, "expected_instance_id": instance}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true, "{raw}");
    assert_eq!(v["verified"], true, "{raw}");
    // 再删一次：v5.2.1 P1-6 空列表且删前未证实目标存在 -> 502 unconfirmed
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{}/wifi/delete", fx.device_id),
            serde_json::json!({"ssid": "MOCKWIFI", "confirm": true, "expected_instance_id": instance}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{raw}");
    assert_eq!(v["verified"], false, "{raw}");
    assert_eq!(v["status"], "unconfirmed", "{raw}");
}
