//! v5.1.1 B路回归：WiFi 预览身份/原子消费、短信后端幂等、通话状态语义、
//! 转发未确认、日志末尾、SIM 清空、OTA 分状态、配置串行/原子消费。
//! 全部 mock 设备，未真机验证。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Method, Request, StatusCode};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::config_routes::{classify_forward_response, ForwardStatus};
use lvyou_smsweb_rust::ctrl::{
    classify_call, wifi_ssid_present, CallStatus, CtrlClient, CtrlError, DeviceTarget,
};
use lvyou_smsweb_rust::devices::NewDevice;
use lvyou_smsweb_rust::mock_device::{spawn_mock, MockConfig, MockHandle};
use lvyou_smsweb_rust::{build_app, AppState};
use serde_json::{json, Value};
use sha2::Digest as _;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-v511b";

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
    let dir = std::env::temp_dir().join(format!("lvyou-v511b-test-{}-{n}", std::process::id()));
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
    let device_id = insert_device(&state, addr, "mockdev00001", "aa:bb:cc:dd:ee:02");
    let app = build_app(state.clone());
    let body = json!({"username": "admin", "password": UI_PASS}).to_string();
    let (status, headers, resp) = send(
        &app,
        req(Method::POST, "/api/login", Some(body), None, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "login body={resp}");
    let cookie = cookie_pair(&headers, "board_mgr_auth").expect("auth cookie");
    let csrf_pair = cookie_pair(&headers, "board_mgr_csrf").expect("csrf cookie");
    let csrf = csrf_pair.split('=').nth(1).unwrap().to_string();
    Fixture {
        app,
        state,
        mock,
        device_id,
        cookie,
        csrf,
    }
}

fn insert_device(state: &AppState, addr: SocketAddr, dev_id: &str, mac: &str) -> i64 {
    state
        .db
        .insert_device(&NewDevice {
            dev_id: dev_id.into(),
            grp: "auto".into(),
            ip: "127.0.0.1".into(),
            port: addr.port() as i64,
            mac: mac.into(),
            user: "admin".into(),
            passwd: "mock-pass".into(),
            alias: "mock-device".into(),
        })
        .expect("insert mock device")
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

async fn post_owned(
    app: axum::Router,
    cookie: String,
    csrf: String,
    uri: String,
    body: Value,
) -> (StatusCode, Value, String) {
    let (status, _, raw) = send(
        &app,
        req(
            Method::POST,
            &uri,
            Some(body.to_string()),
            Some(&cookie),
            Some(&csrf),
        ),
    )
    .await;
    let v = serde_json::from_str(&raw).unwrap_or(Value::Null);
    (status, v, raw)
}

impl Fixture {
    async fn post(&self, uri: &str, body: Value) -> (StatusCode, Value, String) {
        post_owned(
            self.app.clone(),
            self.cookie.clone(),
            self.csrf.clone(),
            uri.to_string(),
            body,
        )
        .await
    }
    fn spawn_post(
        &self,
        uri: &str,
        body: Value,
    ) -> tokio::task::JoinHandle<(StatusCode, Value, String)> {
        let app = self.app.clone();
        let cookie = self.cookie.clone();
        let csrf = self.csrf.clone();
        let uri = uri.to_string();
        tokio::spawn(async move { post_owned(app, cookie, csrf, uri, body).await })
    }
    fn executed(&self) -> Vec<String> {
        self.mock.executed.lock().unwrap().clone()
    }
    async fn wifi_preview(&self, ssid: &str) -> String {
        let (status, v, raw) = self
            .post(
                "/api/devices/batch/wifi/preview",
                json!({"device_ids": [self.device_id], "ssid": ssid, "pwd": "password123"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{raw}");
        v["preview_id"].as_str().unwrap().to_string()
    }
}

// ---------- 01 WiFi 预览身份 + 原子消费 ----------

#[tokio::test]
async fn wifi_preview_replaced_device_rejected_zero_write() {
    let fx = fixture().await;
    let id = fx.device_id;
    let preview_id = fx.wifi_preview("homewifi").await;

    // A 记录被 B 替换：删 A、登记 B（新 instance_id/dev_id/mac/端口），
    // 强制同 id（复现整数主键复用场景）。
    let (addr_b, mock_b) = spawn_mock(MockConfig::default()).await;
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute("DELETE FROM devices WHERE id=?1", rusqlite::params![id])
            .unwrap();
    }
    let id_b = insert_device(&fx.state, addr_b, "mockdev00002", "aa:bb:cc:dd:ee:99");
    if id_b != id {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute(
            "UPDATE devices SET id=?1 WHERE id=?2",
            rusqlite::params![id, id_b],
        )
        .unwrap();
    }

    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/wifi",
            json!({"device_ids": [id], "ssid": "homewifi", "pwd": "password123",
                   "preview_id": preview_id}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{raw}");
    assert!(
        v["detail"].as_str().unwrap_or("").contains("重新预览"),
        "{raw}"
    );
    // B 零写入：无 apadd，热点未变
    assert!(
        !mock_b.executed.lock().unwrap().iter().any(|e| e == "apadd"),
        "B 不得收到写入: {:?}",
        mock_b.executed.lock().unwrap()
    );
    assert_eq!(*mock_b.current_wifi.lock().unwrap(), "mockwifi");
    // 旧预览已失效：再提交仍拒绝
    let (status, _, _) = fx
        .post(
            "/api/devices/batch/wifi",
            json!({"device_ids": [id], "ssid": "homewifi", "pwd": "password123",
                   "preview_id": preview_id}),
        )
        .await;
    assert_ne!(status, StatusCode::OK);
}

#[tokio::test]
async fn wifi_preview_normal_once_and_concurrent_single_winner() {
    let fx = fixture().await;
    let id = fx.device_id;
    // 正常执行一次
    let pid = fx.wifi_preview("homewifi").await;
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/wifi",
            json!({"device_ids": [id], "ssid": "homewifi", "pwd": "password123",
                   "preview_id": pid}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["ok"], true, "{raw}");

    // 并发提交同一预览：只有一个执行权，apadd 只多一次
    let pid2 = fx.wifi_preview("otherwifi").await;
    let before = fx.executed().iter().filter(|e| *e == "apadd").count();
    let body = json!({"device_ids": [id], "ssid": "otherwifi", "pwd": "password123",
                      "preview_id": pid2});
    let h1 = fx.spawn_post("/api/devices/batch/wifi", body.clone());
    let h2 = fx.spawn_post("/api/devices/batch/wifi", body);
    let (s1, _, r1) = h1.await.unwrap();
    let (s2, _, r2) = h2.await.unwrap();
    let oks = [s1, s2].iter().filter(|s| **s == StatusCode::OK).count();
    assert_eq!(oks, 1, "并发只有一个成功: {s1} {r1} / {s2} {r2}");
    let after = fx.executed().iter().filter(|e| *e == "apadd").count();
    assert_eq!(after - before, 1, "apadd 只下发一次");
}

// ---------- 02 短信后端幂等 ----------

fn sms_fingerprint(device_id: i64, slot: i64, phone: &str, content: &str) -> String {
    sha2::Sha256::digest(format!("{device_id}|{slot}|{phone}|{content}").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[tokio::test]
async fn sms_idempotency_pending_before_window_and_cross_key() {
    let fx = fixture().await;
    let id = fx.device_id;
    // 建表 + 基线一条
    let (status, _, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "base", "client_request_id": "req-base"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(fx.mock.sms_count(), 1);

    // 同号同内容只下发一次；同号异内容冲突
    for _ in 0..2 {
        let (status, v, raw) = fx
            .post(
                "/api/sms/send-direct",
                json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                       "content": "hello", "client_request_id": "req-1"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{raw}");
        assert_eq!(v["ok"], true);
    }
    assert_eq!(fx.mock.sms_count(), 2, "同请求号不得重复下发");
    let (status, _, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "different", "client_request_id": "req-1"}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "同号异内容冲突: {raw}");
    assert_eq!(fx.mock.sms_count(), 2);

    // 无请求号重试撞上已处理记录（5s 窗口内）：回放不重发
    let (status, v, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000", "content": "hello"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["deduplicated"], true, "{raw}");
    assert_eq!(fx.mock.sms_count(), 2);

    // 处理中记录（已超过 5s 窗口）优先于窗口判定：不得删占位重发
    let fp = sms_fingerprint(id, 1, "13800138000", "inflight");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute(
            "INSERT INTO comm_sms_requests(request_key,fingerprint,device_id,status,created_ts,updated_ts)
             VALUES(?1,?2,?3,'pending',?4,?4)",
            rusqlite::params![format!("auto:{fp}"), fp, id, now - 60],
        )
        .unwrap();
    }
    let (status, _, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000", "content": "inflight"}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "处理中不得重发: {raw}");
    assert_eq!(fx.mock.sms_count(), 2);

    // 换新请求号撞上同指纹处理中：同样拒绝（丢响应换号重试场景）
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute(
            "UPDATE comm_sms_requests SET request_key='cid:other' WHERE fingerprint=?1",
            rusqlite::params![fp],
        )
        .unwrap();
    }
    let (status, _, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "inflight", "client_request_id": "req-new"}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{raw}");
    assert_eq!(fx.mock.sms_count(), 2);

    // 处理中记录清除后可正常发送；完成后新请求号明确再发允许
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute(
            "DELETE FROM comm_sms_requests WHERE fingerprint=?1",
            rusqlite::params![fp],
        )
        .unwrap();
    }
    let (status, _, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "inflight", "client_request_id": "req-new"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(fx.mock.sms_count(), 3);
}

// ---------- 03 通话状态语义 ----------

#[test]
fn classify_call_contract() {
    assert_eq!(classify_call(Some(401), Some(0)), CallStatus::Accepted);
    assert_eq!(classify_call(Some(402), Some(0)), CallStatus::Completed);
    assert_eq!(classify_call(Some(402), Some(200)), CallStatus::Failed);
    assert_eq!(classify_call(Some(401), Some(101)), CallStatus::Failed);
    assert_eq!(classify_call(None, Some(0)), CallStatus::Unknown);
    assert_eq!(classify_call(Some(999), Some(0)), CallStatus::Unknown);
    assert_eq!(classify_call(Some(402), None), CallStatus::Unknown);
}

#[tokio::test]
async fn dial_status_accepted_completed_failed_unknown() {
    let fx = fixture().await;
    let id = fx.device_id;
    let dial = |fx: &Fixture| {
        let body = json!({"deviceId": id, "slot": 1, "phone": "13800138000"});
        let app = fx.app.clone();
        let cookie = fx.cookie.clone();
        let csrf = fx.csrf.clone();
        async move { post_owned(app, cookie, csrf, "/api/tel/dial".into(), body).await }
    };

    // 401 受理 != 完成
    fx.mock.inject_call_response("teldial", 401, 0);
    let (status, v, raw) = dial(&fx).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["status"], "accepted", "{raw}");
    assert_eq!(v["device_type"], 401);
    assert_eq!(v["device_code"], 0);
    assert_eq!(v["slot"], 1);
    assert_eq!(v["device_id"], id);

    // 402 成功 = 完成
    fx.mock.inject_call_response("teldial", 402, 0);
    let (status, v, raw) = dial(&fx).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["status"], "completed", "{raw}");
    assert_eq!(v["ok"], true);

    // 402 失败
    fx.mock.inject_call_response("teldial", 402, 200);
    let (status, v, raw) = dial(&fx).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{raw}");
    assert_eq!(v["status"], "failed", "{raw}");
    assert_eq!(v["ok"], false);
    assert_eq!(v["device_type"], 402);
    assert_eq!(v["device_code"], 200);

    // 无 type 形态不明 = unknown，不得报 completed
    fx.mock
        .set_next_ctrl_response("teldial", json!({"code": 0, "val": "", "note": "no type"}));
    let (status, v, raw) = dial(&fx).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["status"], "unknown", "{raw}");
    assert_eq!(v["ok"], false);
    assert!(v["device_type"].is_null(), "{raw}");
}

// ---------- 08 日志末尾 + ctrl 透传（挂机接线基础） ----------

fn ctrl_target(addr: SocketAddr) -> DeviceTarget {
    DeviceTarget {
        base_url: format!("http://{addr}"),
        user: "admin".into(),
        password: "mock-pass".into(),
        token: Some("mock-token".into()),
    }
}

#[tokio::test]
async fn httplog_end_no_record_only_for_askhttplog_402_74_200() {
    let (addr, mock) = spawn_mock(MockConfig::default()).await;
    let c = CtrlClient::new(Duration::from_secs(3), true);
    let t = ctrl_target(addr);

    // 第 0 条正常
    let out = c.call(&t, "askhttplog", &["err", "0"]).await.unwrap();
    assert_eq!(out.code, 0);
    assert!(!out.no_record);
    assert_eq!(out.device_type, Some(402));
    assert_eq!(out.sub_type, Some(74));

    // 末条之后：402/74/200 = 无记录，不是业务错误
    let out = c.call(&t, "askhttplog", &["err", "1"]).await.unwrap();
    assert!(out.no_record, "日志末尾应映射无记录: {out:?}");
    assert_eq!(out.code, 200);

    // 其他命令同 code=200 仍业务错误
    mock.set_next_ctrl_response(
        "ping",
        json!({"type": 402, "subType": 13, "code": 200, "val": "", "note": "boom"}),
    );
    let err = c.call(&t, "ping", &[]).await.unwrap_err();
    assert!(
        matches!(
            err,
            CtrlError::BusinessFailed {
                code: Some(200),
                ..
            }
        ),
        "{err:?}"
    );

    // askhttplog 但 subType 不符：仍业务错误
    mock.set_next_ctrl_response(
        "askhttplog",
        json!({"type": 402, "subType": 99, "code": 200, "val": "", "note": "boom"}),
    );
    let err = c.call(&t, "askhttplog", &["err", "9"]).await.unwrap_err();
    assert!(
        matches!(
            err,
            CtrlError::BusinessFailed {
                code: Some(200),
                ..
            }
        ),
        "{err:?}"
    );

    // 挂机 ctrl 层透传：401 受理可区分（device_routes 接线后即挂机状态语义）
    mock.inject_call_response("telhangup", 401, 0);
    let out = c.call_typed(&t, "telhangup", &["2"]).await.unwrap();
    assert_eq!(out.call_status(), CallStatus::Accepted);
    assert_eq!(out.device_type, Some(401));
    mock.inject_call_response("telhangup", 402, 200);
    let f = c.call_typed(&t, "telhangup", &["2"]).await.unwrap_err();
    assert_eq!(f.call_status(), CallStatus::Failed);
    assert_eq!(f.device_type, Some(402));
    assert_eq!(f.code, Some(200));
}

// ---------- 07 WiFi 删除回读核对 helper ----------

#[test]
fn wifi_ssid_present_case_insensitive() {
    let list = json!([{"ssid": "homewifi"}, {"ssid": "Other"}]);
    assert!(wifi_ssid_present(&list, "HomeWiFi"));
    assert!(wifi_ssid_present(&list, "other"));
    assert!(!wifi_ssid_present(&list, "gone"));
    assert!(!wifi_ssid_present(&json!([]), "homewifi"));
    assert!(wifi_ssid_present(&json!(["ABC"]), "abc"));
}

// ---------- 04 转发未确认六形态 ----------

#[test]
fn forward_classify_six_shapes() {
    assert_eq!(
        classify_forward_response(200, "").0,
        ForwardStatus::Unconfirmed
    );
    assert_eq!(
        classify_forward_response(200, "<html>ok</html>").0,
        ForwardStatus::Unconfirmed
    );
    assert_eq!(
        classify_forward_response(200, "{}").0,
        ForwardStatus::Unconfirmed
    );
    assert_eq!(
        classify_forward_response(200, "{\"success\":false}").0,
        ForwardStatus::Failed
    );
    assert_eq!(
        classify_forward_response(200, "{\"code\":7}").0,
        ForwardStatus::Failed
    );
    assert_eq!(
        classify_forward_response(200, "{\"success\":true}").0,
        ForwardStatus::Ok
    );
    assert_eq!(
        classify_forward_response(200, "{\"code\":0}").0,
        ForwardStatus::Ok
    );
    assert_eq!(
        classify_forward_response(500, "{\"success\":true}").0,
        ForwardStatus::Failed
    );
}

#[tokio::test]
async fn forward_unconfirmed_not_counted_and_readback() {
    let fx = fixture().await;
    let id = fx.device_id;
    let url = "https://hooks.example.com/sms";
    let forward = |fx: &Fixture| {
        let body = json!({"device_ids": [id], "expected_instances":{(id.to_string()):fx.state.db.get_device(id).unwrap().unwrap().instance_id},"confirm": true, "forwardUrl": url, "notifyUrl": ""});
        let app = fx.app.clone();
        let cookie = fx.cookie.clone();
        let csrf = fx.csrf.clone();
        async move { post_owned(app, cookie, csrf, "/api/devices/batch/forward".into(), body).await }
    };

    // 空体 / HTML / 空对象 -> unconfirmed，成功计数不含
    for body in ["", "<html><body>saved</body></html>", "{}"] {
        fx.mock.set_next_forward_response(200, body);
        let (status, v, raw) = forward(&fx).await;
        assert_eq!(status, StatusCode::OK, "{raw}");
        assert_eq!(
            v["results"][0]["status"], "unconfirmed",
            "body={body:?} {raw}"
        );
        assert_eq!(v["results"][0]["ok"], false);
        assert_eq!(v["results"][0]["unconfirmed"], true);
        assert_eq!(v["success_count"], 0, "{raw}");
        assert_eq!(v["unconfirmed_count"], 1, "{raw}");
    }

    // 业务失败 -> failed
    fx.mock
        .set_next_forward_response(200, "{\"success\":false}");
    let (_, v, raw) = forward(&fx).await;
    assert_eq!(v["results"][0]["status"], "failed", "{raw}");
    assert_eq!(v["failure_count"], 1, "{raw}");

    // 明确成功 -> ok
    fx.mock.set_next_forward_response(200, "{\"success\":true}");
    let (_, v, raw) = forward(&fx).await;
    assert_eq!(v["results"][0]["status"], "ok", "{raw}");
    assert_eq!(v["success_count"], 1, "{raw}");

    // 回读不一致（配置里是别的 URL）+ 空应答 -> unconfirmed
    *fx.mock.config_text.lock().unwrap() =
        "{\"name\":\"dev1\",\"forwardUrl\":\"https://other.example.com/x\"}".to_string();
    fx.mock.set_next_forward_response(200, "");
    let (_, v, raw) = forward(&fx).await;
    assert_eq!(v["results"][0]["status"], "unconfirmed", "{raw}");
    assert_eq!(v["success_count"], 0, "{raw}");

    // v5.2.1 P1-3：回读已含目标值但基线已有（保存前即是目标值）
    // 不能证明本次保存 -> unconfirmed，不再子串假确认
    *fx.mock.config_text.lock().unwrap() =
        format!("{{\"name\":\"dev1\",\"forwardUrl\":\"{url}\"}}");
    fx.mock.set_next_forward_response(200, "");
    let (_, v, raw) = forward(&fx).await;
    assert_eq!(v["results"][0]["status"], "unconfirmed", "{raw}");
    assert_eq!(v["results"][0]["ok"], false);
    assert_eq!(v["success_count"], 0, "{raw}");
    assert_eq!(v["unconfirmed_count"], 1, "{raw}");
}

// ---------- 09 OTA 分状态 ----------

#[tokio::test]
async fn ota_check_timeout_not_upgrade_triggered() {
    let fx = fixture().await;
    let id = fx.device_id;

    // 纯 check 超时：check_status=timeout，upgrade 未触发
    fx.mock.delay_next_endpoint("chkNewVer", 2000);
    let (status, v, raw) = fx
        .post("/api/devices/batch/ota/check", json!({"device_ids": [id]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let r = &v["results"][0];
    assert_eq!(r["ok"], false, "{raw}");
    assert_eq!(r["check_status"], "timeout", "{raw}");
    assert_eq!(r["upgrade_status"], "not_started", "{raw}");
    assert_eq!(r["upgrade_triggered"], false, "{raw}");
    assert_eq!(r["readback_status"], "not_started", "{raw}");

    // upgrade 预检超时：不得报 pending/已触发，设备未收到升级请求
    fx.mock.delay_next_endpoint("chkNewVer", 2000);
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/ota/upgrade",
            json!({"device_ids": [id], "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let r = &v["results"][0];
    assert_eq!(r["check_status"], "timeout", "{raw}");
    assert_eq!(r["upgrade_triggered"], false, "{raw}");
    assert_eq!(r["pending"], false, "{raw}");
    assert!(
        !fx.executed().iter().any(|e| e == "updOtaOnline"),
        "预检超时不得下发升级: {:?}",
        fx.executed()
    );

    // 正常升级：三状态分开且回读 verified
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/ota/upgrade",
            json!({"device_ids": [id], "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let r = &v["results"][0];
    assert_eq!(r["status"], "upgraded", "{raw}");
    assert_eq!(r["check_status"], "ok", "{raw}");
    assert_eq!(r["upgrade_status"], "triggered", "{raw}");
    assert_eq!(r["upgrade_triggered"], true, "{raw}");
    assert_eq!(r["readback_status"], "verified", "{raw}");
}

// ---------- SIM 清空 ----------

#[tokio::test]
async fn sim_clear_missing_readback_field_not_verified() {
    let fx = fixture().await;
    let id = fx.device_id;
    // 先写入号码并回写 DB
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{id}/sim"),
            json!({"sim1": "13700137000", "sim2": "13600136000"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["verified"], true);

    // 清空但回读缺字段：不得验证通过，DB 不回写
    fx.mock.omit_sim_fields_next_readback();
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{id}/sim"),
            json!({"sim1": "", "sim2": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{raw}");
    assert_ne!(v["ok"], true, "{raw}");
    let dev = fx.state.db.get_device(id).unwrap().unwrap();
    assert_eq!(dev.sim1number, "13700137000", "缺字段不得回写清空");
    assert_eq!(dev.sim2number, "13600136000");

    // 明确空串回读：清空验证通过
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{id}/sim"),
            json!({"sim1": "", "sim2": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["verified"], true, "{raw}");
    let dev = fx.state.db.get_device(id).unwrap().unwrap();
    assert_eq!(dev.sim1number, "");
    assert_eq!(dev.sim2number, "");
}

// ---------- 兼容：配置串行 + 预览原子消费 ----------

async fn config_preview(fx: &Fixture, replacement: &str) -> String {
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({"device_ids": [fx.device_id],
                   "pattern": "(?<=\"name\":\")dev(?=\\d)",
                   "replacement": replacement, "flags": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    v["preview_id"].as_str().unwrap().to_string()
}

fn config_write_body(id: i64, replacement: &str, preview_id: &str) -> Value {
    json!({"device_ids": [id],
           "pattern": "(?<=\"name\":\")dev(?=\\d)",
           "replacement": replacement, "flags": "", "preview_id": preview_id})
}

#[tokio::test]
async fn config_write_serial_per_device_old_rollback_cannot_overwrite() {
    let fx = fixture().await;
    let id = fx.device_id;
    let pid1 = config_preview(&fx, "first").await;
    let pid2 = config_preview(&fx, "second").await;

    // 第一写在设备侧延迟 700ms；第二写并发提交必须串行等待，
    // 之后重读发现配置已变（与自身预览哈希不一致）而跳过，
    // 最终配置只能是 first1，不能被 second 覆盖。
    fx.mock.delay_next_endpoint("updateProf", 700);
    let h1 = fx.spawn_post(
        "/api/devices/batch/config/write",
        config_write_body(id, "first", &pid1),
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    let h2 = fx.spawn_post(
        "/api/devices/batch/config/write",
        config_write_body(id, "second", &pid2),
    );
    let (s1, v1, r1) = h1.await.unwrap();
    let (s2, v2, r2) = h2.await.unwrap();
    assert_eq!(s1, StatusCode::OK, "{r1}");
    assert_eq!(v1["results"][0]["ok"], true, "{r1}");
    assert_eq!(s2, StatusCode::OK, "{r2}");
    assert_eq!(v2["results"][0]["ok"], false, "串行后第二写应跳过: {r2}");
    let cfg = fx.mock.config_text.lock().unwrap().clone();
    assert!(cfg.contains("\"name\":\"first1\""), "最终配置: {cfg}");
    assert!(!cfg.contains("second1"), "旧/并发写不得覆盖: {cfg}");
}

#[tokio::test]
async fn config_preview_concurrent_consume_single_winner() {
    let fx = fixture().await;
    let id = fx.device_id;
    let pid = config_preview(&fx, "node").await;
    let body = config_write_body(id, "node", &pid);
    let h1 = fx.spawn_post("/api/devices/batch/config/write", body.clone());
    let h2 = fx.spawn_post("/api/devices/batch/config/write", body);
    let (s1, _, r1) = h1.await.unwrap();
    let (s2, _, r2) = h2.await.unwrap();
    let oks = [s1, s2].iter().filter(|s| **s == StatusCode::OK).count();
    assert_eq!(
        oks, 1,
        "配置预览并发消费只有一个成功: {s1} {r1} / {s2} {r2}"
    );
    let cfg = fx.mock.config_text.lock().unwrap().clone();
    assert!(cfg.contains("\"name\":\"node1\""), "{cfg}");
}

#[tokio::test]
async fn physical_replacement_blocks_config_and_forward_before_device_write() {
    let fx = fixture().await;
    let id = fx.device_id;
    let original = fx.state.db.get_device(id).unwrap().unwrap();
    // Mock hardware retains a real known devId; DB registration is for A.
    // No hardware is accessed outside this loopback synthetic fixture.
    fx.state.db.lock_conn().execute("UPDATE devices SET devId='registration-A' WHERE id=?1",[id]).unwrap();
    let forward_body=json!({"device_ids":[id],"expected_instances":{
      (id.to_string()):original.instance_id.clone()
    },"confirm":true,"forwardUrl":"https://example.com/new","notifyUrl":""});
    let (_, v, raw)=post_owned(fx.app.clone(),fx.cookie.clone(),fx.csrf.clone(),
      "/api/devices/batch/forward".into(),forward_body).await;
    assert_eq!(v["results"][0]["ok"],false,"{raw}");
    assert_eq!(v["results"][0]["status"],"failed","{raw}");
    assert!(v["results"][0]["error"].as_str().unwrap_or("").contains("身份"),"{raw}");
    let (_,v,raw)=post_owned(fx.app.clone(),fx.cookie.clone(),fx.csrf.clone(),
      "/api/devices/batch/config/read".into(),json!({"device_ids":[id]})).await;
    assert_eq!(v["configs"][0]["ok"],false,"{raw}");
    assert_eq!(fx.mock.forward_config.lock().unwrap().len(),0);
}

#[tokio::test]
async fn new_identity_conflict_after_snapshot_never_dispatches_or_rolls_back() {
    let fx = fixture().await;
    let id = fx.device_id;
    let original = r#"{"wps":"fixture","uip":"192.168.1.1","name":"before"}"#;
    *fx.mock.config_text.lock().unwrap()=original.into();
    let mut payload=json!({"device_ids":[id],"pattern":"before","replacement":"after","flags":""});
    let (status,preview,raw)=post_owned(fx.app.clone(),fx.cookie.clone(),fx.csrf.clone(),
      "/api/devices/batch/config/preview".into(),payload.clone()).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    assert_eq!(preview["previews"][0]["ok"],true,"{raw}");
    payload["preview_id"]=preview["preview_id"].clone();
    // Deterministically model an independently observed identity conflict
    // immediately after the snapshot is saved and before write preflight.
    fx.state.db.lock_conn().execute_batch(
        "CREATE TRIGGER quarantine_on_config_snapshot AFTER INSERT ON config_snapshots
         BEGIN UPDATE devices SET last_seen_source='identity_conflict' WHERE id=NEW.device_id; END;"
    ).unwrap();
    let (_,v,raw)=post_owned(fx.app.clone(),fx.cookie.clone(),fx.csrf.clone(),
      "/api/devices/batch/config/write".into(),payload).await;
    let row=&v["results"][0];
    assert_eq!(row["ok"],false,"{raw}");
    assert_eq!(row["changed"],false,"{raw}");
    assert!(row.get("rollback").is_none(), "no dispatch means no rollback: {raw}");
    let sid=row["snapshot_id"].as_i64().unwrap();
    let status:String=fx.state.db.lock_conn().query_row(
      "SELECT status FROM config_snapshots WHERE id=?1",[sid],|r|r.get(0)).unwrap();
    assert_eq!(status,"not_dispatched");
    assert_eq!(fx.mock.config_text.lock().unwrap().as_str(),original);
    assert!(!fx.mock.executed.lock().unwrap().iter().any(|cmd|cmd=="updateProf"));
}
