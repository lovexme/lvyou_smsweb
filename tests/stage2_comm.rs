//! 阶段2 B路集成测试：短信/拨号/WiFi/SIM/OTA + mock 扩展。
//! spawn_mock + 临时 DB + BMDEVALLOWLOOPBACK（同 top5 fixture 风格）。
//! 全部 mock 假设，未真机验证。ctrl 超时设 800ms 以便 OTA 超时用例快速。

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
const UI_PASS: &str = "Str0ng!pass-stage2";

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
    let dir = std::env::temp_dir().join(format!("lvyou-stage2-test-{}-{n}", std::process::id()));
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
    let state = AppState::new(config).expect("state");
    let device_id = state
        .db
        .insert_device(&NewDevice {
            dev_id: "mockdev00001".into(),
            grp: "auto".into(),
            ip: "127.0.0.1".into(),
            port: addr.port() as i64,
            mac: "aa:bb:cc:dd:ee:02".into(),
            user: "admin".into(),
            passwd: "mock-pass".into(),
            alias: "mock-device".into(),
        })
        .expect("insert mock device");
    let app = build_app(state.clone());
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

impl Fixture {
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

    fn mock_requests(&self) -> Vec<String> {
        self.mock
            .requests_snapshot()
            .iter()
            .map(|r| format!("{} {}?{}", r.method, r.path, r.query))
            .collect()
    }

    fn executed(&self) -> Vec<String> {
        self.mock.executed.lock().unwrap().clone()
    }
}

#[tokio::test]
async fn unauthenticated_comm_routes_401() {
    let fx = fixture().await;
    let id = fx.device_id;
    for (uri, body) in [
        (
            "/api/sms/send-direct".to_string(),
            serde_json::json!({"deviceId": id, "slot": 1, "phone": "13800000000", "content": "hi"}),
        ),
        (
            "/api/tel/dial".to_string(),
            serde_json::json!({"deviceId": id, "slot": 1, "phone": "13800000000"}),
        ),
        (
            "/api/devices/batch/wifi/preview".to_string(),
            serde_json::json!({"device_ids": [id], "ssid": "home", "pwd": "password123"}),
        ),
        (
            "/api/devices/batch/wifi".to_string(),
            serde_json::json!({"device_ids": [id], "ssid": "home", "pwd": "password123"}),
        ),
        (
            "/api/devices/batch/sim".to_string(),
            serde_json::json!({"device_ids": [id], "sim1": "13800000001", "sim2": ""}),
        ),
        (
            format!("/api/devices/{id}/sim"),
            serde_json::json!({"sim1": "13800000001", "sim2": ""}),
        ),
        (
            "/api/devices/batch/ota/check".to_string(),
            serde_json::json!({"device_ids": [id]}),
        ),
        (
            "/api/devices/batch/ota/upgrade".to_string(),
            serde_json::json!({"device_ids": [id], "confirm": true}),
        ),
    ] {
        let (status, _, raw) = send(
            &fx.app,
            req(Method::POST, &uri, Some(body.to_string()), None, None),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri} body={raw}");
    }
    // cookie 鉴权无 CSRF 头 -> 403
    let (status, _, raw) = send(
        &fx.app,
        req(
            Method::POST,
            "/api/sms/send-direct",
            Some(serde_json::json!({"deviceId": id, "slot": 1, "phone": "13800000000", "content": "hi"}).to_string()),
            Some(&fx.cookie),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "csrf body={raw}");
    assert!(fx.mock_requests().is_empty(), "{:?}", fx.mock_requests());
}

#[tokio::test]
async fn sms_success_dedup_and_business_failure() {
    let fx = fixture().await;
    let id = fx.device_id;
    // 成功
    let (status, v, raw) = fx
        .post(
            "/api/sms/send-direct",
            serde_json::json!({
                "deviceId": id, "slot": 1, "phone": "13800138000",
                "content": "验证码123456", "client_request_id": "req-001"
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    assert_eq!(fx.mock.sms_count(), 1);
    // 录制脱敏：content/phone 不留原文
    let reqs = fx.mock_requests().join("\n");
    assert!(reqs.contains("a=sendsms"), "{reqs}");
    assert!(!reqs.contains("123456"), "短信内容泄漏到录制: {reqs}");
    assert!(!reqs.contains("13800138000"), "号码泄漏到录制: {reqs}");
    // 审计不记内容
    let audit = fx.state.db.list_audit(20).unwrap();
    assert!(audit.iter().any(|a| a.action == "sms_send"), "{audit:?}");
    assert!(
        audit.iter().all(|a| !a.detail.contains("123456")),
        "{audit:?}"
    );

    // 同 client_request_id 重复：返回首次结果，不重复下发
    let (status, v, raw) = fx
        .post(
            "/api/sms/send-direct",
            serde_json::json!({
                "deviceId": id, "slot": 1, "phone": "13800138000",
                "content": "验证码123456", "client_request_id": "req-001"
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    assert_eq!(v["deduplicated"], true);
    assert_eq!(fx.mock.sms_count(), 1, "同 id 不得重复下发");

    // 同 id 不同内容 -> 409
    let (status, _, raw) = fx
        .post(
            "/api/sms/send-direct",
            serde_json::json!({
                "deviceId": id, "slot": 1, "phone": "13800138000",
                "content": "另一条", "client_request_id": "req-001"
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{raw}");
    assert_eq!(fx.mock.sms_count(), 1);

    // 设备业务失败 success=false -> 502 不假成功
    fx.mock.fail_next_endpoint("sendsms");
    let (status, v, raw) = fx
        .post(
            "/api/sms/send-direct",
            serde_json::json!({
                "deviceId": id, "slot": 2, "phone": "13900139000",
                "content": "hello", "client_request_id": "req-002"
            }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{raw}");
    assert_ne!(v["ok"], true);
    assert!(
        v["detail"].as_str().unwrap_or("").contains("发送失败"),
        "{raw}"
    );
    assert_eq!(fx.mock.sms_count(), 1, "业务失败不得记为已发送");

    // 校验：号码/内容/slot
    for body in [
        serde_json::json!({"deviceId": id, "slot": 1, "phone": "abc", "content": "x"}),
        serde_json::json!({"deviceId": id, "slot": 1, "phone": "13800138000", "content": "  "}),
        serde_json::json!({"deviceId": id, "slot": 3, "phone": "13800138000", "content": "x"}),
        serde_json::json!({"deviceId": id, "slot": 1, "phone": "13800138000", "content": "x".repeat(501)}),
    ] {
        let (status, _, raw) = fx.post("/api/sms/send-direct", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    }
    // 设备不存在 404
    let (status, _, raw) = fx
        .post(
            "/api/sms/send-direct",
            serde_json::json!({"deviceId": 999999, "slot": 1, "phone": "13800138000", "content": "x", "client_request_id": "req-404"}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{raw}");
}

#[tokio::test]
async fn dial_success_token_rotation_and_failure() {
    let fx = fixture().await;
    let id = fx.device_id;
    // 设备 token 已轮换，DB/缓存无 token -> ctrl 抓取；再轮换后旧缓存失效刷新重试
    let (status, v, raw) = fx
        .post(
            "/api/tel/dial",
            serde_json::json!({"deviceId": id, "slot": 1, "phone": "13800138000", "tts": "您好"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    assert!(!raw.contains("mock-token"), "token 泄漏: {raw}");
    assert_eq!(fx.mock.dial_log.lock().unwrap().len(), 1);

    fx.mock.rotate_token("rotated-token-2");
    let (status, v, raw) = fx
        .post(
            "/api/tel/dial",
            serde_json::json!({"deviceId": id, "slot": 2, "phone": "13900139000", "duration": 60}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "token 失效刷新重试应成功: {raw}");
    assert_eq!(v["ok"], true);
    assert_eq!(fx.mock.dial_log.lock().unwrap().len(), 2);

    // 业务失败不假成功
    *fx.mock.fail_next_cmd.lock().unwrap() = Some("teldial".to_string());
    let (status, v, raw) = fx
        .post(
            "/api/tel/dial",
            serde_json::json!({"deviceId": id, "slot": 1, "phone": "13800138000"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{raw}");
    assert_ne!(v["ok"], true);

    // duration/TTS 上限校验
    for body in [
        serde_json::json!({"deviceId": id, "slot": 1, "phone": "13800138000", "duration": 99999}),
        serde_json::json!({"deviceId": id, "slot": 1, "phone": "13800138000", "tts": "x".repeat(501)}),
        serde_json::json!({"deviceId": id, "slot": 1, "phone": "12"}),
    ] {
        let (status, _, raw) = fx.post("/api/tel/dial", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    }
}

#[tokio::test]
async fn wifi_preview_bind_execute_and_readback() {
    let fx = fixture().await;
    let id = fx.device_id;
    // 无 preview_id 直接执行 -> 400 不下发
    let (status, _, raw) = fx
        .post(
            "/api/devices/batch/wifi",
            serde_json::json!({"device_ids": [id], "ssid": "homewifi", "pwd": "password123"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    assert!(
        !fx.executed().iter().any(|e| e == "apadd"),
        "{:?}",
        fx.executed()
    );

    // preview：确认集快照，密码不回显
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/wifi/preview",
            serde_json::json!({"device_ids": [id, 999999], "ssid": "homewifi", "pwd": "password123"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["preview"], true);
    assert!(!raw.contains("password123"), "密码回显: {raw}");
    let preview_id = v["preview_id"].as_str().expect("preview_id").to_string();
    assert_eq!(v["results"][0]["current_wifi"], "mockwifi");
    assert_eq!(v["results"][0]["new_wifi"], "homewifi");
    assert_eq!(v["results"][1]["ok"], false, "缺失 id 显式失败: {raw}");

    // 执行集被改（少一台）-> 拒绝不下发
    let (status, _, raw) = fx
        .post(
            "/api/devices/batch/wifi",
            serde_json::json!({"device_ids": [id], "ssid": "homewifi", "pwd": "password123", "preview_id": preview_id}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    assert!(
        !fx.executed().iter().any(|e| e == "apadd"),
        "{:?}",
        fx.executed()
    );

    // 按确认集执行：成功 + 回读验证，缺失台显式失败
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/wifi",
            serde_json::json!({"device_ids": [id, 999999], "ssid": "homewifi", "pwd": "password123", "preview_id": preview_id}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["ok"], true, "{raw}");
    assert_eq!(v["results"][0]["verified"], false, "{raw}");
    assert_eq!(v["results"][0]["ssid_present"], true, "{raw}");
    assert_eq!(v["results"][1]["ok"], false);
    assert_eq!(v["results"][1]["error"], "设备不存在");
    assert!(!raw.contains("password123"), "密码回显: {raw}");
    // mock 当前 WiFi 已切换
    assert_eq!(*fx.mock.current_wifi.lock().unwrap(), "homewifi");

    // preview_id 单次使用
    let (status, _, raw) = fx
        .post(
            "/api/devices/batch/wifi",
            serde_json::json!({"device_ids": [id, 999999], "ssid": "homewifi", "pwd": "password123", "preview_id": preview_id}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");

    // 设备业务失败：preview 后注入 apadd 失败 -> 逐台 ok:false
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/wifi/preview",
            serde_json::json!({"device_ids": [id], "ssid": "otherwifi", "pwd": "password456"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let pid2 = v["preview_id"].as_str().unwrap().to_string();
    fx.mock.fail_next_endpoint("apadd");
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/wifi",
            serde_json::json!({"device_ids": [id], "ssid": "otherwifi", "pwd": "password456", "preview_id": pid2}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["ok"], false, "{raw}");

    // ssid/密码校验 + 批量上限
    let (status, _, _) = fx
        .post(
            "/api/devices/batch/wifi/preview",
            serde_json::json!({"device_ids": [id], "ssid": "", "pwd": "password123"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = fx
        .post(
            "/api/devices/batch/wifi/preview",
            serde_json::json!({"device_ids": [id], "ssid": "homewifi", "pwd": "short"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let many: Vec<i64> = (1..=65).collect();
    let (status, _, _) = fx
        .post(
            "/api/devices/batch/wifi/preview",
            serde_json::json!({"device_ids": many, "ssid": "homewifi", "pwd": "password123"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn sim_single_batch_validation_and_no_writeback_on_failure() {
    let fx = fixture().await;
    let id = fx.device_id;
    // 号码格式校验
    let (status, _, raw) = fx
        .post(
            &format!("/api/devices/{id}/sim"),
            serde_json::json!({"sim1": "abc", "sim2": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");

    // 单台成功：回读验证 + DB 回写
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{id}/sim"),
            serde_json::json!({"sim1": "13700137000", "sim2": "13600136000"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    assert_eq!(v["verified"], true);
    let dev = fx.state.db.get_device(id).unwrap().unwrap();
    assert_eq!(dev.sim1number, "13700137000");
    assert_eq!(dev.sim2number, "13600136000");

    // 设备业务失败：502 且 DB 不回写
    fx.mock.fail_next_endpoint("updatePhnum");
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{id}/sim"),
            serde_json::json!({"sim1": "13500135000", "sim2": "13400134000"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{raw}");
    assert_ne!(v["ok"], true);
    let dev = fx.state.db.get_device(id).unwrap().unwrap();
    assert_eq!(dev.sim1number, "13700137000", "失败不得回写 DB");
    assert_eq!(dev.sim2number, "13600136000");

    // 批量：成功台回写、缺失台显式失败
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/sim",
            serde_json::json!({"device_ids": [999999, id], "sim1": "13300133000", "sim2": "", "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["ok"], false);
    assert_eq!(v["results"][0]["error"], "设备不存在");
    assert_eq!(v["results"][1]["ok"], true, "{raw}");
    assert_eq!(v["results"][1]["verified"], true);
    let dev = fx.state.db.get_device(id).unwrap().unwrap();
    assert_eq!(dev.sim1number, "13300133000");
    assert_eq!(dev.sim2number, "");

    // 设备不存在单台 404
    let (status, _, raw) = fx
        .post(
            "/api/devices/999999/sim",
            serde_json::json!({"sim1": "13700137000", "sim2": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{raw}");
}

#[tokio::test]
async fn ota_check_upgrade_confirm_and_timeout_unknown() {
    let fx = fixture().await;
    let id = fx.device_id;
    // check：当前/可用版本
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/ota/check",
            serde_json::json!({"device_ids": [id, 999999]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["ok"], true, "{raw}");
    assert_eq!(v["results"][0]["hasUpdate"], true);
    assert_eq!(v["results"][0]["currentVer"], "1.0.0");
    assert_eq!(v["results"][0]["newVer"], "1.1.0");
    assert_eq!(v["results"][1]["ok"], false, "缺失 id 显式失败");

    // 无 confirm 拦截，不向设备发升级请求
    let (status, _, raw) = fx
        .post(
            "/api/devices/batch/ota/upgrade",
            serde_json::json!({"device_ids": [id]}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    assert!(
        !fx.executed().iter().any(|e| e == "updOtaOnline"),
        "{:?}",
        fx.executed()
    );

    // 升级超时（mock 延迟 2s > ctrl 超时 800ms）-> unknown/pending，不假成功不假失败
    fx.mock.delay_next_endpoint("updOtaOnline", 2000);
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/ota/upgrade",
            serde_json::json!({"device_ids": [id], "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["ok"], false, "{raw}");
    assert_eq!(v["results"][0]["status"], "unknown", "{raw}");
    assert_eq!(v["results"][0]["pending"], true, "{raw}");
}

#[tokio::test]
async fn ota_upgrade_success_readback_and_latest() {
    let fx = fixture().await;
    let id = fx.device_id;
    // 升级成功 + 版本回读验证
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/ota/upgrade",
            serde_json::json!({"device_ids": [id], "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["ok"], true, "{raw}");
    assert_eq!(v["results"][0]["status"], "upgraded");
    assert_eq!(v["results"][0]["verified"], true);
    assert_eq!(v["results"][0]["currentVer"], "1.1.0");
    let dev = fx.state.db.get_device(id).unwrap().unwrap();
    assert_eq!(dev.firmware_version, "1.1.0");

    // 已是最新：check hasUpdate=false，upgrade 单台 latest 不下发
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/ota/check",
            serde_json::json!({"device_ids": [id]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["hasUpdate"], false, "{raw}");
    assert_eq!(v["results"][0]["status"], "latest");

    let before = fx
        .executed()
        .iter()
        .filter(|e| *e == "updOtaOnline")
        .count();
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/ota/upgrade",
            serde_json::json!({"device_ids": [id], "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["ok"], false);
    assert_eq!(v["results"][0]["status"], "latest");
    assert_eq!(v["results"][0]["error"], "已是最新版本");
    let after = fx
        .executed()
        .iter()
        .filter(|e| *e == "updOtaOnline")
        .count();
    assert_eq!(before, after, "已最新不得下发升级");

    // check 业务失败逐台 ok:false
    fx.mock.fail_next_endpoint("chkNewVer");
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/ota/check",
            serde_json::json!({"device_ids": [id]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["ok"], false, "{raw}");
}

#[tokio::test]
async fn ota_binds_confirmed_candidate_before_trigger() {
    let fx = fixture().await;
    let id = fx.device_id;
    let path = "/api/devices/batch/ota/upgrade";
    let (code, _, _) = fx
        .post(
            path,
            serde_json::json!({"device_ids":[id],"confirm":true,"expected_versions":{}}),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let body = serde_json::json!({"device_ids":[id],"confirm":true,
        "expected_versions":{(id.to_string()):"1.1.0"}});
    fx.mock.set_ota_versions("1.0.0", "1.2.0");
    let (_, changed, _) = fx.post(path, body.clone()).await;
    assert_eq!(changed["results"][0]["check_status"], "changed");
    assert_eq!(changed["results"][0]["upgrade_triggered"], false);
    assert!(!fx.mock_requests().join(" ").contains("updOtaOnline"));
    fx.mock.set_ota_versions("1.0.0", "1.1.0");
    let (_, accepted, _) = fx.post(path, body).await;
    assert_eq!(accepted["results"][0]["status"], "upgraded");
}

#[tokio::test]
async fn stale_confirmation_never_targets_a_new_instance() {
    use serde_json::json;
    let fx = fixture().await;
    let id = fx.device_id;
    let (_, checked, _) = fx
        .post("/api/devices/batch/ota/check", json!({"device_ids":[id]}))
        .await;
    let instance = checked["results"][0]["instance_id"].as_str().unwrap();
    assert!(!instance.is_empty());
    let before = fx.mock_requests();
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute(
            "UPDATE devices SET instance_id='replacement' WHERE id=?1",
            [id],
        )
        .unwrap();
    let batch = json!({(id.to_string()): instance});
    let single = format!("/api/devices/{id}/sim");
    for (uri, body) in [
        (
            "/api/devices/batch/ota/upgrade",
            json!({"device_ids":[id],"confirm":true,"expected_instances":batch,"expected_versions":{(id.to_string()):"1.1.0"}}),
        ),
        (
            "/api/devices/batch/sim",
            json!({"device_ids":[id],"confirm":true,"sim1":"13700137001","sim2":"13600136001","expected_instances":batch}),
        ),
        (
            single.as_str(),
            json!({"sim1":"13700137001","sim2":"13600136001","expected_instance_id":instance}),
        ),
        (
            "/api/sms/send-direct",
            json!({"deviceId":id,"slot":1,"phone":"10086","content":"test","expected_instance_id":instance}),
        ),
        (
            "/api/tel/dial",
            json!({"deviceId":id,"slot":1,"phone":"10086","expected_instance_id":instance}),
        ),
    ] {
        let (status, _, raw) = fx.post(uri, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} {raw}");
        assert!(raw.contains("设备身份已变化"), "{uri} {raw}");
    }
    assert_eq!(fx.mock_requests(), before);
}

#[tokio::test]
async fn expired_ledger_resubmission_is_unknown_without_dispatch() {
    let fx = fixture().await;
    let id = fx.device_id;
    fx.state.db.0.lock().unwrap().execute(
        "INSERT INTO sms_sent(request_key,device_id,slot,phone,content,status,created_ts,updated_ts) VALUES ('old-ledger',?1,1,'10086','fixture','dispatched',1,1)",[id]
    ).unwrap();
    let (http, body, raw) = fx.post("/api/sms/send-direct", serde_json::json!({"deviceId":id,"slot":1,"phone":"10086","content":"fixture","client_request_id":"old-ledger"})).await;
    assert_eq!(http, StatusCode::OK, "{raw}");
    assert_eq!(body["status"], "unknown", "{raw}");
    assert!(fx.mock_requests().is_empty());
}

#[tokio::test]
async fn ota_needs_coherent_metadata_and_does_not_override_explicit_false() {
    let check = "/api/devices/batch/ota/check";
    let upgrade = "/api/devices/batch/ota/upgrade";
    for (current, new, has_update) in [("1.0", "1.1", false), ("", "1.1", true), ("1.1", "1.1", true)] {
        let fx = fixture().await;
        let id = fx.device_id;
        fx.mock.set_ota_metadata(current, new, has_update);
        let (_, result, _) = fx.post(check, serde_json::json!({"device_ids":[id]})).await;
        let row = &result["results"][0];
        if has_update {
            assert_eq!(row["ok"], false, "{row}");
        } else {
            assert_eq!(row["hasUpdate"], false, "{row}");
        }
        let (_, result, _) = fx.post(upgrade, serde_json::json!({"device_ids":[id],"confirm":true})).await;
        assert_eq!(result["results"][0]["upgrade_triggered"], false);
        assert!(!fx.mock_requests().join(" ").contains("updOtaOnline"));
    }
}

#[tokio::test]
async fn ota_device_503_is_unknown_not_rejected() {
    let fx = fixture().await;
    let id = fx.device_id;
    fx.mock.set_ota_versions("1.0.0", "1.1.0");
    fx.mock.fail_next_endpoint("updOtaOnline-http-503");
    let (_, outcome, _) = fx.post(
        "/api/devices/batch/ota/upgrade",
        serde_json::json!({"device_ids":[id],"confirm":true}),
    ).await;
    let row = &outcome["results"][0];
    assert_eq!(row["status"], "unknown", "{row}");
    assert_eq!(row["pending"], true);
    assert_eq!(row["upgrade_may_have_triggered"], true);
    assert_eq!(row["upgrade_triggered"], false);
    let count = fx.mock_requests().iter().filter(|r|r.contains("updOtaOnline")).count();
    let (_, retry, raw) = fx.post("/api/devices/batch/ota/upgrade", serde_json::json!({"device_ids":[id],"confirm":true})).await;
    assert_eq!(retry["results"][0]["status"], "pending", "{raw}");
    assert_eq!(fx.mock_requests().iter().filter(|r|r.contains("updOtaOnline")).count(), count);
    let (_, check, _) = fx.post("/api/devices/batch/ota/check", serde_json::json!({"device_ids":[id]})).await;
    assert_eq!(check["results"][0]["status"], "pending");
    fx.mock.set_ota_versions("1.1.0","1.2.0");
    let (_, check, _) = fx.post("/api/devices/batch/ota/check", serde_json::json!({"device_ids":[id]})).await;
    assert_eq!(check["results"][0]["hasUpdate"], true);
}

#[tokio::test]
async fn ota_without_flag_accepts_complete_differing_versions() {
    let fx = fixture().await;
    let id = fx.device_id;
    fx.mock.set_ota_versions("1.0.0", "1.1.0");
    fx.mock.fail_next_endpoint("chkNewVer-no-flag");
    let (_, response, _) = fx.post(
        "/api/devices/batch/ota/check",
        serde_json::json!({"device_ids":[id]}),
    ).await;
    let row = &response["results"][0];
    assert_eq!(row["ok"], true, "{row}");
    assert_eq!(row["hasUpdate"], true);
}


#[tokio::test]
async fn sms_service_error_after_dispatch_is_unknown_and_replay_only() {
    let fx=fixture().await;
    let body=serde_json::json!({"deviceId":fx.device_id,"slot":1,"phone":"10086","content":"fixture","client_request_id":"after-dispatch"});
    fx.mock.fail_next_endpoint("sendsms-after-dispatch-503");
    let (_, response, raw)=fx.post("/api/sms/send-direct",body.clone()).await;
    assert_eq!(response["status"],"unknown","{raw}");
    let count=fx.mock_requests().len();
    let (_, retry, raw)=fx.post("/api/sms/send-direct",body).await;
    assert_eq!(retry["status"],"unknown","{raw}");
    assert_eq!(fx.mock_requests().len(),count);
    let instance = fx.state.db.get_device(fx.device_id).unwrap().unwrap().instance_id;
    lvyou_smsweb_rust::inbox_routes::apply_sms_push_input(&fx.state, &lvyou_smsweb_rust::inbox_routes::SmsPushInput {
        event_id: 1, msg_type: 502, device_id: Some(fx.device_id), dev_id_text: "mockdev00001".into(),
        instance_id: instance, slot: Some(1), peer: "10086".into(), event_ts: lvyou_smsweb_rust::db::now_ts(),
        raw: serde_json::json!({"tid":"after-dispatch","smsSendMr":[17]})
    }).unwrap();
    let (_, replay, raw)=fx.post("/api/sms/send-direct",serde_json::json!({"deviceId":fx.device_id,
        "slot":1,"phone":"10086","content":"fixture","client_request_id":"after-dispatch","replay_only":true})).await;
    assert_eq!(replay["status"],"sent","{raw}");
}

#[tokio::test]
async fn sms_bound_request_id_rejects_sender_change_even_after_cache_cleanup() {
    let fx=fixture().await;
    let id=fx.device_id;
    fx.state.db.lock_conn().execute("UPDATE devices SET sim1number='10010',sim1_status='OK',lastSeen=?1 WHERE id=?2",
        rusqlite::params![lvyou_smsweb_rust::db::now_ts(),id]).unwrap();
    let dev=fx.state.db.get_device(id).unwrap().unwrap();
    let mut body=serde_json::json!({"deviceId":id,"slot":1,"phone":"10086","content":"fixture","client_request_id":"bound",
        "expected_instance_id":dev.instance_id,"expected_number":" 10010 "});
    let (status, _, raw)=fx.post("/api/sms/send-direct",body.clone()).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    fx.state.db.lock_conn().execute("DELETE FROM comm_sms_requests WHERE request_key='cid:bound'",[]).unwrap();
    body["expected_number"]=serde_json::json!("10010");
    let count=fx.mock_requests().len();
    let (_, replay,raw)=fx.post("/api/sms/send-direct",body.clone()).await;
    assert_eq!(replay["deduplicated"],true,"{raw}");
    fx.state.db.lock_conn().execute("UPDATE devices SET sim1number='10011' WHERE id=?1",[id]).unwrap();
    let mut changed=body;
    changed["expected_number"]=serde_json::json!("10011");
    let (status,_,raw)=fx.post("/api/sms/send-direct",changed).await;
    assert_eq!(status,StatusCode::CONFLICT,"{raw}");
    assert_eq!(fx.mock_requests().len(),count);
}

#[tokio::test]
async fn wifi_empty_200_same_ssid_is_not_verified() {
    let fx=fixture().await;
    let body=serde_json::json!({"device_ids":[fx.device_id],"ssid":"mockwifi","pwd":"password123"});
    let (_, preview,_)=fx.post("/api/devices/batch/wifi/preview",body.clone()).await;
    let mut apply=body;
    apply["preview_id"]=preview["preview_id"].clone();
    fx.mock.fail_next_endpoint("apadd-empty-200");
    let (_, result,raw)=fx.post("/api/devices/batch/wifi",apply).await;
    assert_eq!(result["results"][0]["status"],"unconfirmed","{raw}");
    assert_eq!(result["results"][0]["verified"],false);
}

#[tokio::test]
async fn ota_unresolved_claim_survives_reopen_and_manual_resolution_never_dispatches() {
    let fx=fixture().await;
    let id=fx.device_id;
    fx.mock.fail_next_endpoint("updOtaOnline-http-503");
    let (_, initial,raw)=fx.post("/api/devices/batch/ota/upgrade",serde_json::json!({"device_ids":[id],"confirm":true})).await;
    assert_eq!(initial["results"][0]["status"],"unknown","{raw}");
    let reopen=AppState::new(fx.state.config.clone()).unwrap();
    let app=build_app(reopen);
    let call=|uri:&str, body:serde_json::Value| req(Method::POST,uri,Some(body.to_string()),Some(&fx.cookie),Some(&fx.csrf));
    let (status,_,raw)=send(&app,call("/api/devices/batch/ota/check",serde_json::json!({"device_ids":[id]}))).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    let v:serde_json::Value=serde_json::from_str(&raw).unwrap();
    let row=&v["results"][0];
    assert_eq!(row["status"],"pending","{raw}");
    let mut resolve=serde_json::json!({"deviceId":id,"expected_instance_id":row["instance_id"],
      "expected_current":row["currentVer"],"expected_candidate":row["newVer"],"pending_claim":row["pending_claim"]});
    let count=fx.mock_requests().iter().filter(|r|r.contains("updOtaOnline")).count();
    let (status,_,raw)=send(&app,call("/api/devices/batch/ota/resolve",resolve.clone())).await;
    assert_eq!(status,StatusCode::BAD_REQUEST,"{raw}");
    resolve["confirm"]=serde_json::json!(true);
    let (status,_,raw)=send(&app,call("/api/devices/batch/ota/resolve",resolve)).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    assert_eq!(fx.mock_requests().iter().filter(|r|r.contains("updOtaOnline")).count(),count);
    let (status,_,raw)=send(&app,call("/api/devices/batch/ota/check",serde_json::json!({"device_ids":[id]}))).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    let v:serde_json::Value=serde_json::from_str(&raw).unwrap();
    assert_eq!(v["results"][0]["hasUpdate"],true,"{raw}");
}

#[tokio::test]
async fn mixed_legacy_and_bound_sms_share_pending_guard_both_directions() {
    let fx = fixture().await;
    let id = fx.device_id;
    fx.state.db.lock_conn().execute(
        "UPDATE devices SET sim1number='10010',sim1_status='OK',lastSeen=?1 WHERE id=?2",
        rusqlite::params![lvyou_smsweb_rust::db::now_ts(),id],
    ).unwrap();
    let dev = fx.state.db.get_device(id).unwrap().unwrap();
    for (index, bound_first) in [true,false].into_iter().enumerate() {
        let legacy = serde_json::json!({"deviceId":id,"slot":1,"phone":"10086","content":format!("mixed fixture {index}")});
        let mut modern = legacy.clone();
        modern["expected_instance_id"] = serde_json::json!(dev.instance_id);
        modern["expected_number"] = serde_json::json!(" 10010 ");
        modern["client_request_id"] = serde_json::json!(format!("mixed-{index}"));
        let (first,second) = if bound_first {(modern,legacy)} else {(legacy,modern)};
        let guard = lvyou_smsweb_rust::db::device_write_lock(id).lock_owned().await;
        let before = fx.mock.sms_count();
        let (first_response, second_response) = tokio::join!(
            fx.post("/api/sms/send-direct", first),
            async {
                // Wait until the first claim is durable, while blocking its
                // hardware command. The other API shape must not claim.
                for _ in 0..100 {
                    let n: i64 = fx.state.db.lock_conn().query_row(
                        "SELECT COUNT(*) FROM comm_sms_requests WHERE status='pending'",
                        [], |r|r.get(0),
                    ).unwrap_or(0);
                    if n>0 { break; }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                let response=fx.post("/api/sms/send-direct",second).await;
                drop(guard);
                response
            }
        );
        assert_eq!(first_response.0,StatusCode::OK,"{}",first_response.2);
        assert_eq!(second_response.0,StatusCode::CONFLICT,"{}",second_response.2);
        assert_eq!(second_response.1["status"],"pending");
        assert_eq!(fx.mock.sms_count(),before+1);
    }
    // Completed cross-client no-ID retry must not send again either.
    let legacy=serde_json::json!({"deviceId":id,"slot":1,"phone":"10086","content":"complete mixed"});
    let mut modern=legacy.clone();
    modern["expected_instance_id"]=serde_json::json!(dev.instance_id);
    modern["expected_number"]=serde_json::json!("10010");
    modern["client_request_id"]=serde_json::json!("complete-mixed");
    assert_eq!(fx.post("/api/sms/send-direct",modern).await.0,StatusCode::OK);
    let before=fx.mock.sms_count();
    let (status,v,raw)=fx.post("/api/sms/send-direct",legacy).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    assert_eq!(v["deduplicated"],true);
    assert_eq!(fx.mock.sms_count(),before);
}

#[tokio::test]
async fn historical_bound_sms_replay_uses_ledger_without_redispatch() {
    use sha2::{Digest,Sha256};
    let fx = fixture().await;
    let id=fx.device_id;
    fx.state.db.lock_conn().execute(
        "UPDATE devices SET sim1number='10010',sim1_status='OK',lastSeen=?1 WHERE id=?2",
        rusqlite::params![lvyou_smsweb_rust::db::now_ts(),id],
    ).unwrap();
    let dev=fx.state.db.get_device(id).unwrap().unwrap();
    let mut body=serde_json::json!({"deviceId":id,"slot":1,"phone":"10086","content":"legacy fixture",
        "client_request_id":"historical", "expected_instance_id":dev.instance_id,"expected_number":"10010"});
    assert_eq!(fx.post("/api/sms/send-direct",body.clone()).await.0,StatusCode::OK);
    let fp=format!("{:x}",Sha256::digest(format!("{id}|1|10086|legacy fixture").as_bytes()));
    {
        // Exact pre-sender-v2 storage shape, preserving original instance.
        let conn=fx.state.db.lock_conn();
        conn.execute("UPDATE comm_sms_requests SET fingerprint=?1,dedupe_fingerprint='',sender_scope='' WHERE request_key='cid:historical'",[fp]).unwrap();
        conn.execute("UPDATE sms_sent SET request_fingerprint='',status='delivered' WHERE request_key='historical'",[]).unwrap();
    }
    let before=fx.mock.sms_count();
    for replay_only in [false,true] {
        body["replay_only"]=serde_json::json!(replay_only);
        let (status,v,raw)=fx.post("/api/sms/send-direct",body.clone()).await;
        assert_eq!(status,StatusCode::OK,"{raw}");
        assert_eq!(v["status"],"delivered","{raw}");
        assert_eq!(v["sender_binding_unverified"],true,"{raw}");
    }
    fx.state.db.lock_conn().execute("DELETE FROM comm_sms_requests WHERE request_key='cid:historical'",[]).unwrap();
    let (status,v,raw)=fx.post("/api/sms/send-direct",body.clone()).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    assert_eq!(v["status"],"delivered");
    body["expected_instance_id"]=serde_json::json!("different-instance");
    let (_,v,raw)=fx.post("/api/sms/send-direct",body.clone()).await;
    assert_eq!(v["status"],"unknown","{raw}");
    body["replay_only"]=serde_json::json!(false);
    assert_eq!(fx.post("/api/sms/send-direct",body).await.0,StatusCode::CONFLICT);
    assert_eq!(fx.mock.sms_count(),before);
}

#[tokio::test]
async fn cross_client_unknown_sms_requires_deliberate_new_request() {
    let fx=fixture().await;
    let id=fx.device_id;
    fx.state.db.lock_conn().execute("UPDATE devices SET sim1number='10010',sim1_status='OK',lastSeen=?1 WHERE id=?2",
        rusqlite::params![lvyou_smsweb_rust::db::now_ts(),id]).unwrap();
    let instance=fx.state.db.get_device(id).unwrap().unwrap().instance_id;
    let legacy=serde_json::json!({"deviceId":id,"slot":1,"phone":"10086","content":"uncertain synthetic"});
    let mut bound=legacy.clone();
    bound["expected_instance_id"]=serde_json::json!(instance);
    bound["expected_number"]=serde_json::json!("10010");
    bound["client_request_id"]=serde_json::json!("uncertain-original");
    fx.mock.fail_next_endpoint("sendsms-after-dispatch-503");
    let (_,v,raw)=fx.post("/api/sms/send-direct",bound.clone()).await;
    assert_eq!(v["status"],"unknown","{raw}");
    assert_eq!(fx.mock.sms_count(),1);
    // A new client ID, or legacy automatic repeat, cannot silently send;
    // even cache loss must not bypass the persistent ledger.
    fx.state.db.lock_conn().execute("DELETE FROM comm_sms_requests",[]).unwrap();
    let (_,v,raw)=fx.post("/api/sms/send-direct",legacy).await;
    assert_eq!(v["status"],"unknown","{raw}");
    bound["client_request_id"]=serde_json::json!("uncertain-new");
    let (s,v,raw)=fx.post("/api/sms/send-direct",bound.clone()).await;
    assert_eq!(s,StatusCode::CONFLICT,"{raw}");
    assert_eq!(v["status"],"unknown","{raw}");
    assert_eq!(fx.mock.sms_count(),1);
    // Explicitly re-send with an independent ID only after user confirmation.
    bound["confirm_resend"]=serde_json::json!(true);
    let (s,_,raw)=fx.post("/api/sms/send-direct",bound.clone()).await;
    assert_eq!(s,StatusCode::OK,"{raw}");
    assert_eq!(fx.mock.sms_count(),2);
    // New ID remains idempotent despite deliberate resend flag.
    assert_eq!(fx.post("/api/sms/send-direct",bound).await.0,StatusCode::OK);
    assert_eq!(fx.mock.sms_count(),2);
}

#[tokio::test]
async fn expired_claim_waiting_behind_device_lock_cannot_dispatch_or_release_successor() {
    let fx=fixture().await;
    let id=fx.device_id;
    let body=serde_json::json!({"deviceId":id,"slot":1,"phone":"10086","content":"queued synthetic","client_request_id":"queued-generation"});
    let guard=lvyou_smsweb_rust::db::device_write_lock(id).lock_owned().await;
    let (a,b)=tokio::join!(
        fx.post("/api/sms/send-direct",body.clone()),
        async {
            let mut old=String::new();
            for _ in 0..100 {
                old=fx.state.db.lock_conn().query_row(
                    "SELECT claim_generation FROM comm_sms_requests WHERE request_key='cid:queued-generation'",
                    [],|r|r.get::<_,String>(0)
                ).unwrap_or_default();
                if !old.is_empty(){break;}
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert!(!old.is_empty(),"original request never reached pending");
            fx.state.db.lock_conn().execute("UPDATE comm_sms_requests SET created_ts=created_ts-3600 WHERE request_key='cid:queued-generation'",[]).unwrap();
            let (response,_) = tokio::join!(fx.post("/api/sms/send-direct",body),async {
                let mut successor=false;
                for _ in 0..100 {
                    let current=fx.state.db.lock_conn().query_row(
                        "SELECT claim_generation FROM comm_sms_requests WHERE request_key='cid:queued-generation'",
                        [],|r|r.get::<_,String>(0)
                    ).unwrap_or_default();
                    if !current.is_empty() && current!=old{successor=true;break;}
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                assert!(successor,"successor not installed");
                drop(guard);
            });
            response
        }
    );
    assert_eq!(a.1["status"],"not_dispatched","{}",a.2);
    assert_eq!(b.0,StatusCode::OK,"{}",b.2);
    assert_eq!(fx.mock.sms_count(),1);
    let n:i64=fx.state.db.lock_conn().query_row("SELECT COUNT(*) FROM sms_sent WHERE request_key='queued-generation'",[],|r|r.get(0)).unwrap();
    assert_eq!(n,1);
}

#[tokio::test]
async fn wifi_preview_preserves_current_ssid_whitespace() {
    let fx=fixture().await;
    *fx.mock.current_wifi.lock().unwrap()=" Office ".into();
    let (status,v,raw)=fx.post("/api/devices/batch/wifi/preview",
        serde_json::json!({"device_ids":[fx.device_id],"ssid":"Other","pwd":"password123"})).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    assert_eq!(v["results"][0]["current_wifi"]," Office ","{raw}");
}

#[tokio::test]
async fn sim_batch_keeps_live_slot_and_requires_explicit_intent() {
    use serde_json::json;
    let fx = fixture().await;
    let id = fx.device_id;
    let path = "/api/devices/batch/sim";
    let (status, _, raw) = fx.post(&format!("/api/devices/{id}/sim"),
        json!({"sim1":"13800138001","sim2":"13800138002"})).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    for second in [json!(null), json!(""), json!({"action":"keep"}), json!({"action":"set","number":""})] {
        let (status, _, raw) = fx.post(path, json!({"device_ids":[id],"confirm":true,
            "sim1":{"action":"keep"},"sim2":second})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    }
    let (_, data, raw) = fx.post(path, json!({"device_ids":[id],"confirm":true,
        "sim1":{"action":"set","number":"13500135001"},"sim2":{"action":"keep"}})).await;
    assert_eq!(data["results"][0]["verified"], true, "{raw}");
    let d = fx.state.db.get_device(id).unwrap().unwrap();
    assert_eq!(d.sim1number, "13500135001");
    assert_eq!(d.sim2number, "13800138002");
    let (_, data, raw) = fx.post(path, json!({"device_ids":[id],"confirm":true,
        "sim1":{"action":"keep"},"sim2":{"action":"clear"}})).await;
    assert_eq!(data["results"][0]["verified"], true, "{raw}");
    let d = fx.state.db.get_device(id).unwrap().unwrap();
    assert_eq!(d.sim1number, "13500135001");
    assert!(d.sim2number.is_empty());
}

// ---- 5.9.11：真机固件 chkNewVer 只回 hasUpdate/newVer（不带 curVer） ----

#[tokio::test]
async fn ota_check_without_curver_falls_back_to_device_info() {
    let fx = fixture().await;
    let id = fx.device_id;
    // 真机 DEV_VER="X31v135"、chkNewVer 无 curVer：归一化后 current=v135 / new=166
    fx.state.db.lock_conn().execute(
        "UPDATE devices SET firmware_version='v135' WHERE id=?1",
        rusqlite::params![id],
    ).unwrap();
    fx.mock.set_ota_metadata("", "166", true);
    let (_, check, raw) = fx.post("/api/devices/batch/ota/check", serde_json::json!({"device_ids":[id]})).await;
    let row = &check["results"][0];
    assert_eq!(row["ok"], true, "{raw}");
    assert_eq!(row["hasUpdate"], true, "{raw}");
    assert_eq!(row["status"], "update_available", "{raw}");
    assert_eq!(row["currentVer"], "v135", "{raw}");
    assert_eq!(row["newVer"], "166", "{raw}");
}

#[tokio::test]
async fn ota_upgrade_treats_v_prefix_as_same_version() {
    let fx = fixture().await;
    let id = fx.device_id;
    // 设备报 v166 且 newVer=166：同版本，升级必须走「已是最新」不下发
    fx.mock.set_ota_metadata("v166", "166", false);
    let (_, r, raw) = fx.post("/api/devices/batch/ota/upgrade",
        serde_json::json!({"device_ids":[id],"confirm":true})).await;
    assert_eq!(r["results"][0]["status"], "latest", "{raw}");
    assert!(!fx.mock_requests().join(" ").contains("updOtaOnline"));
}
