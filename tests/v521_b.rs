//! v5.2.1 B路回归：确认门（P1-1）/ WiFi 批量逐台身份复核（P1-2）/
//! 短信 pending 租约恢复（P1-4）/ restart 四态与 WiFi 删除
//! verified 形态判定（P1-6）/ 拨号挂机短信 status 契约。
//! 全部 mock 设备，未真机验证。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Method, Request, StatusCode};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::devices::NewDevice;
use lvyou_smsweb_rust::mock_device::{spawn_mock, spawn_mock_on, MockConfig, MockHandle};
use lvyou_smsweb_rust::{build_app, AppState};
use serde_json::{json, Value};
use sha2::Digest as _;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-v521b";

struct Fixture {
    app: axum::Router,
    state: std::sync::Arc<AppState>,
    mocks: Vec<MockHandle>,
    device_ids: Vec<i64>,
    cookie: String,
    csrf: String,
}

impl Fixture {
    fn mock(&self) -> &MockHandle {
        &self.mocks[0]
    }
    fn device_id(&self) -> i64 {
        self.device_ids[0]
    }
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
}

async fn fixture_n(n: usize) -> Fixture {
    let mut mocks = Vec::new();
    let mut addrs = Vec::new();
    // devices.ip UNIQUE 且 127.0.0.2+ 会被环境代理拦截：
    // 第 1 台 127.0.0.1，其余绑 ::1 并用 ::1 的不同文本形态区分 ip 列。
    const IP_FORMS: [&str; 5] = ["127.0.0.1", "::1", "0::1", "0:0::1", "0:0:0::1"];
    for i in 0..n {
        let bind: SocketAddr = if i == 0 {
            "127.0.0.1:0".parse().unwrap()
        } else {
            "[::1]:0".parse().unwrap()
        };
        let (addr, mock) = spawn_mock_on(MockConfig::default(), bind).await;
        mock.set_reported_dev_id(Some(&format!("mockdev{i:05}")));
        addrs.push(addr);
        mocks.push(mock);
    }
    let seq = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-v521b-test-{}-{seq}", std::process::id()));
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
    map.insert("BMCTRLTIMEOUTMS".to_string(), "3000".to_string());
    let config = Config::from_map(&map).expect("config");
    let state = AppState::new(config).expect("state");
    let mut device_ids = Vec::new();
    for (i, addr) in addrs.iter().enumerate() {
        let id = state
            .db
            .insert_device(&NewDevice {
                dev_id: format!("mockdev{i:05}"),
                grp: "auto".into(),
                ip: IP_FORMS[i].to_string(),
                port: addr.port() as i64,
                mac: format!("aa:bb:cc:dd:ee:{i:02x}"),
                user: "admin".into(),
                passwd: "mock-pass".into(),
                alias: format!("mock-device-{i}"),
            })
            .expect("insert mock device");
        device_ids.push(id);
    }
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
        mocks,
        device_ids,
        cookie,
        csrf,
    }
}

async fn fixture() -> Fixture {
    fixture_n(1).await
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

fn cookie_pair(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|c| c.starts_with(&format!("{name}=")))
        .map(|c| c.split(';').next().unwrap_or("").to_string())
}

fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn sms_fingerprint(device_id: i64, slot: i64, phone: &str, content: &str) -> String {
    sha2::Sha256::digest(format!("{device_id}|{slot}|{phone}|{content}").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// ---------- P1-1 确认门 ----------

#[tokio::test]
async fn sim_batch_confirm_gate_zero_device_request() {
    let fx = fixture().await;
    let id = fx.device_id();

    // 无 confirm / confirm:false：400 且设备零请求
    for body in [
        json!({"device_ids": [id], "sim1": "13700137000", "sim2": "13600136000"}),
        json!({"device_ids": [id], "sim1": "13700137000", "sim2": "13600136000",
               "confirm": false}),
    ] {
        let (status, v, raw) = fx.post("/api/devices/batch/sim", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
        assert!(
            v["detail"].as_str().unwrap_or("").contains("confirm"),
            "{raw}"
        );
    }
    assert!(
        fx.mock().requests_snapshot().is_empty(),
        "无 confirm 不得向设备发任何请求: {:?}",
        fx.mock().requests_snapshot()
    );

    // WiFi 批量无 preview_id 保持拒绝、零 apadd
    let (status, _, raw) = fx
        .post(
            "/api/devices/batch/wifi",
            json!({"device_ids": [id], "ssid": "homewifi", "pwd": "password123"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    assert!(!fx
        .mock()
        .executed
        .lock()
        .unwrap()
        .iter()
        .any(|e| e == "apadd"));

    // confirm:true 正常执行并回读 verified
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/sim",
            json!({"device_ids": [id], "sim1": "13700137000", "sim2": "13600136000",
                   "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["ok"], true, "{raw}");
    assert_eq!(v["results"][0]["status"], "verified", "{raw}");
    assert_eq!(v["results"][0]["verified"], true, "{raw}");
    assert_eq!(
        *fx.mock().sim_numbers.lock().unwrap(),
        ("13700137000".to_string(), "13600136000".to_string())
    );

    // SIM 单台报告未涉及，保持原契约（带 confirm 亦兼容）
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{id}/sim"),
            json!({"sim1": "13700137001", "sim2": "13600136001", "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["verified"], true, "{raw}");
}

// ---------- P1-2 WiFi 批量逐台复核 ----------

#[tokio::test]
async fn wifi_batch_per_device_identity_recheck_blocks_replaced() {
    // 5 台：前 4 台第一批（并发 4），第 5 台第二批；
    // 第一台 apadd 延迟 900ms，期间把第 5 台替换为另一硬件。
    let fx = fixture_n(5).await;
    let ids = fx.device_ids.clone();
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/wifi/preview",
            json!({"device_ids": ids, "ssid": "newwifi", "pwd": "password123"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let preview_id = v["preview_id"].as_str().unwrap().to_string();

    fx.mocks[0].delay_next_endpoint("apadd", 900);
    let handle = fx.spawn_post(
        "/api/devices/batch/wifi",
        json!({"device_ids": ids, "ssid": "newwifi", "pwd": "password123",
               "preview_id": preview_id}),
    );
    // 等第一台 apadd 到达（证明整批核对已通过、执行已开始）
    let mut started = false;
    for _ in 0..200 {
        if fx.mocks[0]
            .requests_snapshot()
            .iter()
            .any(|r| r.path == "/ap")
        {
            started = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(started, "第一台 apadd 应已开始");

    // 执行期间替换第 5 台：新硬件（新 instance/devId/mac/端口指向 mock B）
    let (addr_b, mock_b) = spawn_mock(MockConfig::default()).await;
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute(
            "UPDATE devices SET devId='mockdev-replaced', mac='aa:bb:cc:dd:ee:99', \
             instance_id='inst-replaced-b', port=?2 WHERE id=?1",
            rusqlite::params![ids[4], addr_b.port() as i64],
        )
        .unwrap();
    }

    let (status, v, raw) = handle.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{raw}");
    for i in 0..4 {
        assert_eq!(v["results"][i]["ok"], true, "第{}台应成功: {raw}", i + 1);
        assert_eq!(v["results"][i]["status"], "accepted", "{raw}");
        assert_eq!(v["results"][i]["verified"], false, "{raw}");
    }
    // 第 5 台逐台复核拦截：未下发、identity_changed
    assert_eq!(v["results"][4]["ok"], false, "{raw}");
    assert_eq!(v["results"][4]["status"], "identity_changed", "{raw}");
    assert!(
        !mock_b.executed.lock().unwrap().iter().any(|e| e == "apadd"),
        "替换后的设备不得收到写入"
    );
    assert!(
        !fx.mocks[4]
            .executed
            .lock()
            .unwrap()
            .iter()
            .any(|e| e == "apadd"),
        "原第 5 台 mock 也不得收到写入"
    );
    assert_eq!(*mock_b.current_wifi.lock().unwrap(), "mockwifi");
}

// ---------- P1-4 短信 pending 租约 ----------

#[tokio::test]
async fn sms_pending_lease_expired_recovers_fresh_dedups() {
    let fx = fixture().await;
    let id = fx.device_id();
    // 基线发送建表
    let (status, v, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "base", "client_request_id": "req-base"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["status"], "accepted", "{raw}");
    assert_eq!(v["recovered_from_unknown"], false, "{raw}");
    assert_eq!(fx.mock().sms_count(), 1);

    // 过期 pending（1 小时前，租约 120s）：同请求号恢复发送
    let fp = sms_fingerprint(id, 1, "13800138000", "recover-me");
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute(
            "INSERT INTO comm_sms_requests(request_key,fingerprint,device_id,status,created_ts,updated_ts)
             VALUES('cid:req-expired',?1,?2,'pending',?3,?3)",
            rusqlite::params![fp, id, now_ts() - 3600],
        )
        .unwrap();
    }
    let (status, v, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "recover-me", "client_request_id": "req-expired"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "过期 pending 应可恢复: {raw}");
    assert_eq!(v["status"], "accepted", "{raw}");
    assert_eq!(v["recovered_from_unknown"], true, "{raw}");
    assert_eq!(fx.mock().sms_count(), 2);
    // 恢复后同请求号回放，不再重复下发
    let (status, v, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "recover-me", "client_request_id": "req-expired"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["deduplicated"], true, "{raw}");
    assert_eq!(fx.mock().sms_count(), 2);

    // 过期 pending 换新请求号同内容：同样恢复（不僵死）
    let fp2 = sms_fingerprint(id, 1, "13800138000", "recover-two");
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute(
            "INSERT INTO comm_sms_requests(request_key,fingerprint,device_id,status,created_ts,updated_ts)
             VALUES('cid:req-old',?1,?2,'pending',?3,?3)",
            rusqlite::params![fp2, id, now_ts() - 3600],
        )
        .unwrap();
    }
    let (status, v, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "recover-two", "client_request_id": "req-new"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["recovered_from_unknown"], true, "{raw}");
    assert_eq!(fx.mock().sms_count(), 3);

    // 未过期 pending：仍去重（同号与无号同内容均 409 pending）
    let fp3 = sms_fingerprint(id, 1, "13800138000", "inflight-fresh");
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute(
            "INSERT INTO comm_sms_requests(request_key,fingerprint,device_id,status,created_ts,updated_ts)
             VALUES('cid:req-fresh',?1,?2,'pending',?3,?3)",
            rusqlite::params![fp3, id, now_ts() - 10],
        )
        .unwrap();
    }
    for body in [
        json!({"deviceId": id, "slot": 1, "phone": "13800138000",
               "content": "inflight-fresh", "client_request_id": "req-fresh"}),
        json!({"deviceId": id, "slot": 1, "phone": "13800138000",
               "content": "inflight-fresh"}),
        json!({"deviceId": id, "slot": 1, "phone": "13800138000",
               "content": "inflight-fresh", "client_request_id": "new-resend", "confirm_resend": true}),
    ] {
        let (status, v, raw) = fx.post("/api/sms/send-direct", body).await;
        assert_eq!(status, StatusCode::CONFLICT, "未过期仍去重: {raw}");
        assert_eq!(v["dispatched"], false, "{raw}");
        assert_eq!(v["status"], "pending", "{raw}");
        assert_eq!(v["ok"], false, "{raw}");
    }
    assert_eq!(fx.mock().sms_count(), 3, "在途不得重复下发");
}

#[tokio::test]
async fn sms_finalize_failure_marked_then_recoverable() {
    let fx = fixture().await;
    let id = fx.device_id();
    // 基线建表
    let (status, _, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "base", "client_request_id": "req-base"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");

    // 注入 finalize 失败：status->done 的 UPDATE 被触发器中止
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute_batch(
            "CREATE TRIGGER fail_sms_finalize BEFORE UPDATE OF status ON comm_sms_requests
             WHEN NEW.status='done'
             BEGIN SELECT RAISE(ABORT, 'injected finalize failure'); END;",
        )
        .unwrap();
    }
    let (status, v, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "finalize-me", "client_request_id": "req-fin"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "设备已受理结果不变: {raw}");
    assert_eq!(v["status"], "accepted", "{raw}");
    assert_eq!(v["finalize_failed"], true, "finalize 失败不得忽略: {raw}");
    assert_eq!(fx.mock().sms_count(), 2);

    // 租约内重试：409 pending，不重复下发
    let (status, v, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "finalize-me", "client_request_id": "req-fin"}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{raw}");
    assert_eq!(v["status"], "pending", "{raw}");
    assert_eq!(fx.mock().sms_count(), 2);

    // 解除故障 + pending 过期：台账已有受理记录，只能回放
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute_batch("DROP TRIGGER fail_sms_finalize;")
            .unwrap();
        conn.execute(
            "UPDATE comm_sms_requests SET created_ts=?1 WHERE request_key='cid:req-fin'",
            rusqlite::params![now_ts() - 3600],
        )
        .unwrap();
    }
    let (status, v, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "finalize-me", "client_request_id": "req-fin"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["recovered_from_unknown"], false, "{raw}");
    assert_eq!(v["deduplicated"], true, "{raw}");
    assert_eq!(v["status"], "accepted", "{raw}");
    assert_eq!(fx.mock().sms_count(), 2);
}

// ---------- P1-6 restart 四态 ----------

#[tokio::test]
async fn restart_status_accepted_completed_failed_unknown() {
    let fx = fixture_n(2).await;
    let id = fx.device_ids[0];
    let instances: serde_json::Map<String, Value> = fx
        .device_ids
        .iter()
        .map(|id| {
            (
                id.to_string(),
                json!(fx.state.db.get_device(*id).unwrap().unwrap().instance_id),
            )
        })
        .collect();
    let confirmed = json!({"confirm": true, "expected_instance_id": instances[&id.to_string()]});
    let uri = format!("/api/devices/{id}/restart");

    // 无 confirm：400 零请求
    let (status, _, raw) = fx.post(&uri, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    assert!(!fx
        .mock()
        .executed
        .lock()
        .unwrap()
        .iter()
        .any(|e| e == "restart"));

    // 401 受理：ok 但 status=accepted，不得报完成
    fx.mock().set_next_ctrl_response(
        "restart",
        json!({"type": 401, "subType": 15, "code": 0, "val": "5",
               "note": "Reboot after 5 seconds", "devId": "mockdev00000"}),
    );
    let (status, v, raw) = fx.post(&uri, confirmed.clone()).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true, "{raw}");
    assert_eq!(v["status"], "accepted", "{raw}");
    assert_eq!(v["device_type"], 401, "{raw}");
    assert_eq!(v["code"], 0, "{raw}");

    // 402 完成（mock 默认形态）
    let (status, v, raw) = fx.post(&uri, confirmed.clone()).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["status"], "completed", "{raw}");
    assert_eq!(v["device_type"], 402, "{raw}");

    // 402 + code!=0 明确失败：非 200、status=failed
    fx.mock().set_next_ctrl_response(
        "restart",
        json!({"type": 402, "subType": 15, "code": 200, "val": "",
               "note": "mock restart failed", "devId": "mockdev00000"}),
    );
    let (status, v, raw) = fx.post(&uri, confirmed.clone()).await;
    assert_ne!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], false, "{raw}");
    assert_eq!(v["status"], "failed", "{raw}");
    assert_eq!(v["code"], 200, "{raw}");

    // 无 type：unknown，ok=false 不报完成
    fx.mock().set_next_ctrl_response(
        "restart",
        json!({"subType": 15, "code": 0, "val": "", "note": "no type"}),
    );
    let (status, v, raw) = fx.post(&uri, confirmed.clone()).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], false, "{raw}");
    assert_eq!(v["status"], "unknown", "{raw}");
    assert_eq!(v["device_type"], Value::Null, "{raw}");

    // 卡槽重启同四态（401 受理）
    fx.mock().set_next_ctrl_response(
        "slotrst",
        json!({"type": 401, "subType": 19, "code": 0, "val": "",
               "note": "slot restart accepted", "devId": "mockdev00000"}),
    );
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{id}/slot/2/restart"),
            json!({"confirm": true, "slot": 2, "expected_instance_id": instances[&id.to_string()]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["status"], "accepted", "{raw}");
    assert_eq!(v["slot"], 2, "{raw}");

    // 批量逐台四态 + 计数：第 1 台 401 受理、第 2 台 402 完成
    fx.mocks[0].set_next_ctrl_response(
        "restart",
        json!({"type": 401, "subType": 15, "code": 0, "val": "5",
               "note": "accepted", "devId": "mockdev00000"}),
    );
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/restart",
            json!({"device_ids": fx.device_ids, "confirm": true, "expected_instances": instances}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["status"], "accepted", "{raw}");
    assert_eq!(v["results"][0]["ok"], true, "{raw}");
    assert_eq!(v["results"][0]["device_type"], 401, "{raw}");
    assert_eq!(v["results"][1]["status"], "completed", "{raw}");
    assert_eq!(v["accepted_count"], 1, "{raw}");
    assert_eq!(v["completed_count"], 1, "{raw}");
    assert_eq!(v["success_count"], 2, "{raw}");
}

// ---------- P1-6 WiFi 删除 verified 形态 ----------

#[tokio::test]
async fn wifi_delete_verified_only_on_known_shape_target_gone() {
    let fx = fixture().await;
    let id = fx.device_id();
    let uri = format!("/api/devices/{id}/wifi/delete");
    let instance = fx.state.db.get_device(id).unwrap().unwrap().instance_id;
    let delete = |ssid: &str| {
        let body = json!({"ssid": ssid, "confirm": true, "expected_instance_id": instance});
        let app = fx.app.clone();
        let cookie = fx.cookie.clone();
        let csrf = fx.csrf.clone();
        let uri = uri.clone();
        async move { post_owned(app, cookie, csrf, uri, body).await }
    };

    // 形态正常、删后仍有其他 SSID 且目标消失 -> verified
    *fx.mock().wifi_store.lock().unwrap() = vec![
        ("mockwifi".into(), "mockpass123".into()),
        ("otherwifi".into(), "otherpass123".into()),
    ];
    let (status, v, raw) = delete("mockwifi").await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true, "{raw}");
    assert_eq!(v["verified"], true, "{raw}");
    assert_eq!(v["status"], "ok", "{raw}");

    // 删前含目标、删后空列表（形态正常）-> verified
    *fx.mock().wifi_store.lock().unwrap() = vec![("onlywifi".into(), "onlypass123".into())];
    let (status, v, raw) = delete("onlywifi").await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(
        v["verified"], true,
        "删前有目标删后空列表应 verified: {raw}"
    );

    // 形态不明：空串 / null / 未知对象 / 纯文本 -> 502 unconfirmed
    for (ssid, val) in [
        ("target-a", json!("")),
        ("target-b", Value::Null),
        ("target-c", json!({"unexpected": 1})),
        ("target-d", json!("plain-text-error")),
        ("target-e", json!(123)),
    ] {
        *fx.mock().wifi_store.lock().unwrap() = vec![(ssid.into(), "password123".into())];
        fx.mock().set_wifi_store_val_override(Some(val));
        let (status, v, raw) = delete(ssid).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{raw}");
        assert_eq!(v["ok"], false, "形态不明不得 ok: {raw}");
        assert_eq!(v["verified"], false, "{raw}");
        assert_eq!(v["status"], "unconfirmed", "{raw}");
        assert_eq!(v["unconfirmed"], true, "{raw}");
    }

    // 空列表且删前未证实目标存在 -> 502 unconfirmed（数组与 JSON 字符串两形态）
    for val in [json!([]), json!("[]")] {
        fx.mock().set_wifi_store_val_override(Some(val));
        let (status, v, raw) = delete("never-existed").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{raw}");
        assert_eq!(v["verified"], false, "空列表无基线不得 verified: {raw}");
        assert_eq!(v["status"], "unconfirmed", "{raw}");
    }

    // 形态正常但目标仍存在 -> 502 unconfirmed
    fx.mock()
        .set_wifi_store_val_override(Some(json!("[{\"ssid\":\"stillhere\"}]")));
    let (status, v, raw) = delete("stillhere").await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{raw}");
    assert_eq!(v["verified"], false, "{raw}");
    assert_eq!(v["status"], "unconfirmed", "{raw}");

    fx.mock().set_wifi_store_val_override(None);
}

// ---------- 拨号/挂机/短信 status 契约（供 D 路文案） ----------

#[tokio::test]
async fn dial_hangup_sms_status_contract() {
    let fx = fixture().await;
    let id = fx.device_id();

    // 拨号 401 受理 / 402 完成 / code!=0 失败 / 无 type 未知
    for (resp, want_status, want_ok) in [
        (
            json!({"type": 401, "subType": 0, "code": 0, "val": "", "note": "accepted"}),
            "accepted",
            true,
        ),
        (
            json!({"type": 402, "subType": 0, "code": 0, "val": "", "note": "done"}),
            "completed",
            true,
        ),
        (
            json!({"type": 402, "subType": 0, "code": 200, "val": "", "note": "failed"}),
            "failed",
            false,
        ),
        (
            json!({"subType": 0, "code": 0, "val": "", "note": "no type"}),
            "unknown",
            false,
        ),
    ] {
        fx.mock().set_next_ctrl_response("teldial", resp);
        let (status, v, raw) = fx
            .post(
                "/api/tel/dial",
                json!({"deviceId": id, "slot": 1, "phone": "13800138000"}),
            )
            .await;
        assert_eq!(v["status"], want_status, "dial {raw} (http {status})");
        assert_eq!(v["ok"], want_ok, "dial {raw}");
        assert!(
            v.get("device_type").is_some(),
            "dial 须透传 device_type: {raw}"
        );
        assert!(v.get("code").is_some(), "dial 须透传 code: {raw}");
    }

    // 挂机同四态（抽查受理/完成）
    for (resp, want_status) in [
        (
            json!({"type": 401, "subType": 24, "code": 0, "val": "", "note": "accepted"}),
            "accepted",
        ),
        (
            json!({"type": 402, "subType": 24, "code": 0, "val": "", "note": "done"}),
            "completed",
        ),
    ] {
        fx.mock().set_next_ctrl_response("telhangup", resp);
        let (status, v, raw) = fx
            .post("/api/tel/hangup", json!({"deviceId": id, "slot": 1}))
            .await;
        assert_eq!(status, StatusCode::OK, "{raw}");
        assert_eq!(v["status"], want_status, "hangup {raw}");
        assert_eq!(v["ok"], true, "{raw}");
    }

    // 短信：受理 accepted（非已发送）/ 明确失败 failed，字段齐全
    let (status, v, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "contract-ok", "client_request_id": "req-contract-1"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true, "{raw}");
    assert_eq!(v["status"], "accepted", "{raw}");
    assert_eq!(v["deduplicated"], false, "{raw}");
    assert!(v["request_key"].is_string(), "{raw}");

    fx.mock().fail_next_endpoint("sendsms");
    let (status, v, raw) = fx
        .post(
            "/api/sms/send-direct",
            json!({"deviceId": id, "slot": 1, "phone": "13800138000",
                   "content": "contract-fail", "client_request_id": "req-contract-2"}),
        )
        .await;
    assert_ne!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], false, "{raw}");
    assert_eq!(v["status"], "failed", "明确失败不得报 unknown: {raw}");
    assert!(v["detail"].is_string(), "{raw}");
}

#[tokio::test]
async fn replay_only_missing_request_never_contacts_device() {
    let fx = fixture().await;
    let (status, v, _) = fx
        .post(
            "/api/sms/send-direct",
            json!({
              "deviceId":fx.device_id(), "slot":1, "phone":"12345", "content":"local",
              "client_request_id":"missing-key", "replay_only":true
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["status"], "unknown");
    assert_eq!(fx.mock().sms_count(), 0);
}

#[tokio::test]
async fn sms_rejected_before_dispatch_has_no_pending_result() {
    let fx = fixture().await;
    // 虚构设备。前十次验证找不到设备，第十一次达到发送限额，均不得下发。
    for i in 0..11 {
        let (status, body, raw) = fx
            .post(
                "/api/sms/send-direct",
                json!({
                    "deviceId": fx.device_id()+999, "slot":1, "phone":"12345", "content":"local",
                    "client_request_id":format!("rejected-{i}")
                }),
            )
            .await;
        assert_eq!(
            status,
            if i < 10 {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::TOO_MANY_REQUESTS
            },
            "{raw}"
        );
        assert_eq!(body["status"], "not_dispatched", "{raw}");
        assert_eq!(body["ok"], false);
    }
    assert_eq!(fx.mock().sms_count(), 0);
}

#[tokio::test]
async fn sms555_ledger_controls_replay_after_expiration() {
    let fx = fixture().await;
    let id = fx.device_id();
    let path = "/api/sms/send-direct";
    let mut body =
        json!({"deviceId":id,"slot":1,"phone":"10086","content":"one","client_request_id":"old"});
    assert_eq!(fx.post(path, body.clone()).await.1["status"], "accepted");
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute_batch(
            "UPDATE comm_sms_requests SET status='pending',created_ts=created_ts-3600;
         UPDATE sms_sent SET status='delivered';",
        )
        .unwrap();
    for query in [true, false] {
        body["replay_only"] = json!(query);
        let (_, v, raw) = fx.post(path, body.clone()).await;
        assert_eq!(v["status"], "delivered", "{raw}");
        assert_eq!(v["deduplicated"], true);
    }
    fx.state.db.0.lock().unwrap().execute("INSERT INTO comm_sms_requests(request_key,fingerprint,device_id,status,created_ts,updated_ts)
            VALUES('cid:old',?1,?2,'done',?3,?3)",rusqlite::params![sms_fingerprint(id,1,"10086","one"),id,now_ts()-8*86400]).unwrap();
    body["content"] = json!("two");
    assert_eq!(fx.post(path, body).await.0, StatusCode::CONFLICT);
    assert_eq!(fx.mock().sms_count(), 1);
}

#[tokio::test]
async fn sms555_ledger_write_failures_are_visible() {
    let fx = fixture().await;
    let path = "/api/sms/send-direct";
    let body = json!({"deviceId":fx.device_id(),"slot":1,"phone":"10086","content":"one","client_request_id":"audit"});
    fx.state.db.0.lock().unwrap().execute_batch("CREATE TRIGGER fail_insert BEFORE INSERT ON sms_sent BEGIN SELECT RAISE(FAIL,'mock'); END;").unwrap();
    let (status, v, raw) = fx.post(path, body.clone()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{raw}");
    assert_eq!(v["status"], "not_dispatched");
    assert_eq!(fx.mock().sms_count(), 0);
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute_batch(
            "DROP TRIGGER fail_insert;
        CREATE TRIGGER fail_update BEFORE UPDATE ON sms_sent BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
    for _ in 0..2 {
        let (_, v, raw) = fx.post(path, body.clone()).await;
        assert_eq!(v["status"], "accepted", "{raw}");
        assert_eq!(v["finalize_failed"], true, "{raw}");
    }
    assert_eq!(fx.mock().sms_count(), 1);
}

#[tokio::test]
async fn sms555_stale_sender_rejected_before_dispatch() {
    let fx = fixture().await;
    let id = fx.device_id();
    let path = "/api/sms/send-direct";
    let mut body = json!({"deviceId":id,"slot":1,"phone":"10086","content":"one","client_request_id":"check","expected_number":"10000"});
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute(
            "UPDATE devices SET sim1number='10010',sim1_status='OK',lastSeen=?1",
            [now_ts()],
        )
        .unwrap();
    assert_eq!(
        fx.post(path, body.clone()).await.1["status"],
        "not_dispatched"
    );
    assert_eq!(
        fx.post("/api/tel/dial", body.clone()).await.0,
        StatusCode::BAD_REQUEST
    );
    body["expected_number"] = json!("10010");
    assert_eq!(fx.post(path, body.clone()).await.1["status"], "accepted");
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute("UPDATE devices SET sim1_status='NOSIM'", [])
        .unwrap();
    body["replay_only"] = json!(true);
    assert_eq!(fx.post(path, body.clone()).await.1["status"], "accepted");
    assert_eq!(
        fx.post("/api/tel/dial", body).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fx.post(
            path,
            json!({"deviceId":id,"phone":"10010","content":"two","slot":1})
        )
        .await
        .1["status"],
        "not_dispatched"
    );
    assert_eq!(fx.mock().sms_count(), 1);
}

#[tokio::test]
async fn sms_lookup_marks_expired_dispatch_unknown_without_any_send() {
    // A restarted service can retain an unfinished ledger row. No device
    // exists in this fixture, so the lookup must depend only on the ledger.
    let fx = fixture_n(0).await;
    let now = now_ts();
    let path = "/api/sms/send-direct";
    let cases = [
        ("fresh", "dispatched", now, "pending"),
        ("expired", "dispatched", now - 3600, "unknown"),
        ("delivered", "delivered", now - 3600, "delivered"),
    ];
    for (key, stored, created, expected) in cases {
        fx.state
            .db
            .0
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO sms_sent(request_key,device_id,slot,phone,content,status,created_ts,updated_ts)\
                 VALUES (?1,7,1,'10086','fixture',?2,?3,?3)",
                rusqlite::params![key, stored, created],
            )
            .unwrap();
        let body = json!({
            "deviceId": 7, "slot": 1, "phone": "10086", "content": "fixture",
            "client_request_id": key, "replay_only": true
        });
        let (http, result, raw) = fx.post(path, body).await;
        assert_eq!(http, StatusCode::OK, "{raw}");
        assert_eq!(result["status"], expected, "{raw}");
        let persisted: String = fx
            .state
            .db
            .0
            .lock()
            .unwrap()
            .query_row(
                "SELECT status FROM sms_sent WHERE request_key=?1",
                [key],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(persisted, stored, "a lookup must not mutate the ledger");
    }
}

#[tokio::test]
async fn expired_sms_lookup_agrees_with_history() {
    let fx = fixture_n(0).await;
    fx.state.db.0.lock().unwrap().execute("INSERT INTO sms_sent(request_key,device_id,slot,phone,content,status,created_ts,updated_ts) VALUES ('expired',7,1,'10086','fixture','dispatched',?1,?1)",[now_ts()-3600]).unwrap();
    let (_,v,_)=fx.post("/api/sms/send-direct",json!({"deviceId":7,"slot":1,"phone":"10086","content":"fixture","client_request_id":"expired","replay_only":true})).await;
    let (_, _, raw) = send(
        &fx.app,
        req(Method::GET, "/api/sms/sent", None, Some(&fx.cookie), None),
    )
    .await;
    let list: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["status"], "unknown");
    assert_eq!(v["status"], list["items"][0]["status"]);
}
#[tokio::test]
async fn replacement_ignores_old_probe() {
    let fx = fixture_n(1).await;
    fx.mock().set_delay_ms(200);
    let t = tokio::spawn(lvyou_smsweb_rust::probe::probe_round(fx.state.clone()));
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        while !fx
            .mock()
            .requests_snapshot()
            .iter()
            .any(|r| !r.path.is_empty())
        {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(!t.is_finished());
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute(
            "UPDATE devices SET instance_id='replacement',ip='127.0.0.2',lastSeen=0",
            [],
        )
        .unwrap();
    assert_eq!(t.await.unwrap(), (0, 1));
    assert_eq!(
        fx.state
            .db
            .get_device(fx.device_id())
            .unwrap()
            .unwrap()
            .last_seen,
        0
    );
}
#[tokio::test]
async fn replacement_during_precheck_stops_ota() {
    let fx = fixture_n(1).await;
    fx.mock().delay_next_endpoint("chkNewVer", 600);
    let t=fx.spawn_post("/api/devices/batch/ota/upgrade",json!({"device_ids":[fx.device_id()],"confirm":true,"expected_versions":{(fx.device_id().to_string()):"1.1.0"}}));
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        while !fx
            .mock()
            .requests_snapshot()
            .iter()
            .any(|r| r.path == "/ota")
        {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(!t.is_finished());
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute(
            "UPDATE devices SET instance_id='replacement',ip='127.0.0.2',lastSeen=0",
            [],
        )
        .unwrap();
    let (_, v, raw) = t.await.unwrap();
    assert_eq!(v["results"][0]["upgrade_triggered"], false, "{raw}");
    assert!(!fx
        .mock()
        .requests_snapshot()
        .iter()
        .any(|r| r.query.contains("updOtaOnline")));
}
#[tokio::test]
async fn replacement_during_sim_readback_preserves_new_number() {
    let fx = fixture_n(1).await;
    fx.mock().delay_next_endpoint("getHtmlData_index", 500);
    let t = fx.spawn_post(
        &format!("/api/devices/{}/sim", fx.device_id()),
        json!({"sim1":"13700137001","sim2":"13600136001","confirm":true}),
    );
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        while !fx
            .mock()
            .requests_snapshot()
            .iter()
            .any(|r| r.query.contains("getHtmlData_index"))
        {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(!t.is_finished());
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute(
            "UPDATE devices SET instance_id='replacement',sim1number='new-card',ip='127.0.0.2'",
            [],
        )
        .unwrap();
    let (_, v, raw) = t.await.unwrap();
    assert_ne!(v["ok"], true, "{raw}");
    assert_eq!(
        fx.state
            .db
            .get_device(fx.device_id())
            .unwrap()
            .unwrap()
            .sim1number,
        "new-card"
    );
}
#[tokio::test]
async fn successful_ota_check_updates_last_seen() {
    let fx = fixture_n(1).await;
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute("UPDATE devices SET lastSeen=0", [])
        .unwrap();
    let (_, v, _) = fx
        .post(
            "/api/devices/batch/ota/check",
            json!({"device_ids":[fx.device_id()]}),
        )
        .await;
    assert_eq!(v["results"][0]["ok"], true);
    assert!(
        fx.state
            .db
            .get_device(fx.device_id())
            .unwrap()
            .unwrap()
            .last_seen
            > 0
    );
}

#[tokio::test]
async fn stale_hangup_does_not_contact_replacement() {
    let fx = fixture_n(1).await;
    let (code, _, _) = fx
        .post(
            "/api/tel/hangup",
            json!({"deviceId":fx.device_id(),"slot":1,"expected_instance_id":"stale"}),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(fx.mock().requests_snapshot().is_empty());
}
