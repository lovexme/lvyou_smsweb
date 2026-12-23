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
async fn unauthenticated_new_routes_401() {
    let fx = fixture().await;
    let id = fx.device_id;
    for (method, uri, body) in [
        (Method::GET, "/api/devices".to_string(), None),
        (Method::GET, format!("/api/devices/{id}/detail"), None),
        (Method::GET, format!("/api/devices/{id}/wifi/store"), None),
        (Method::GET, format!("/api/devices/{id}/stat"), None),
        (Method::GET, format!("/api/devices/{id}/card?slot=1"), None),
        (
            Method::GET,
            format!("/api/devices/{id}/http-log/switch"),
            None,
        ),
        (
            Method::GET,
            format!("/api/devices/{id}/http-log/count"),
            None,
        ),
        (Method::GET, format!("/api/devices/{id}/http-log/0"), None),
        (
            Method::POST,
            "/api/tel/hangup".to_string(),
            Some(serde_json::json!({"deviceId": id}).to_string()),
        ),
        (
            Method::POST,
            format!("/api/devices/{id}/restart"),
            Some(serde_json::json!({"confirm": true}).to_string()),
        ),
        (
            Method::POST,
            "/api/devices/batch/restart".to_string(),
            Some(serde_json::json!({"device_ids": [id], "confirm": true}).to_string()),
        ),
        (
            Method::POST,
            format!("/api/devices/{id}/ping"),
            Some("{}".to_string()),
        ),
    ] {
        let (status, _, raw) = send(&fx.app, req(method, &uri, body, None, None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri} body={raw}");
    }
    // 未登录不得触达设备
    assert!(fx.mock_cmds().is_empty(), "{:?}", fx.mock_cmds());
}

#[tokio::test]
async fn list_no_credentials_and_offline_then_ping_online() {
    let fx = fixture().await;
    let (status, v, raw) = fx.get("/api/devices?page=1&page_size=10").await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["total"], 1);
    assert_eq!(v["online_count"], 0);
    assert_eq!(v["offline_count"], 1);
    assert_eq!(v["items"][0]["status"], "offline");
    assert!(!raw.contains("mock-pass"), "passwd 泄漏: {raw}");
    assert!(!raw.contains("mock-token"), "token 泄漏: {raw}");
    assert!(v["items"][0].get("passwd").is_none());
    assert!(v["items"][0].get("token").is_none());

    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{}/ping", fx.device_id),
            serde_json::json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    assert_eq!(v["status"], "online");
    assert!(fx.mock_received_cmd("ping"));

    let (status, v, raw) = fx.get("/api/devices").await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["online_count"], 1);
    assert_eq!(v["offline_count"], 0);
    assert_eq!(v["items"][0]["status"], "online");
}

#[tokio::test]
async fn hangup_and_wifi_store_and_detail() {
    let fx = fixture().await;
    let (status, v, raw) = fx
        .post(
            "/api/tel/hangup",
            serde_json::json!({"deviceId": fx.device_id}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    assert!(fx.mock_received_cmd("telhangup"), "{:?}", fx.mock_cmds());

    let (status, v, raw) = fx
        .get(&format!("/api/devices/{}/wifi/store", fx.device_id))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    assert_eq!(
        v["instance_id"],
        fx.state
            .db
            .get_device(fx.device_id)
            .unwrap()
            .unwrap()
            .instance_id
    );
    assert!(v["wifilist"].is_array(), "{raw}");
    assert!(!v["wifilist"].as_array().unwrap().is_empty(), "{raw}");
    assert!(!raw.contains("mockpass123"), "wifi 密码泄漏: {raw}");

    let (status, v, raw) = fx
        .get(&format!("/api/devices/{}/detail", fx.device_id))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["device"]["id"], fx.device_id);
    assert!(
        v["wifilist"].is_array() && !v["wifilist"].as_array().unwrap().is_empty(),
        "{raw}"
    );
    assert_eq!(v["forwardconfig"], serde_json::json!({}));
    assert!(v.get("wifi_error").is_none(), "{raw}");
    assert!(
        !raw.contains("mock-pass") && !raw.contains("mock-token"),
        "{raw}"
    );
}

#[tokio::test]
async fn restart_confirm_gate_and_success() {
    let fx = fixture().await;
    let instance = fx
        .state
        .db
        .get_device(fx.device_id)
        .unwrap()
        .unwrap()
        .instance_id;
    // 无 confirm：400 且 mock 未收到 restart
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{}/restart", fx.device_id),
            serde_json::json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    assert!(
        v["detail"].as_str().unwrap_or("").contains("confirm"),
        "{raw}"
    );
    assert!(!fx.mock_received_cmd("restart"), "{:?}", fx.mock_cmds());

    // wifi delete 无 confirm 同样拦截
    let (status, _, raw) = fx
        .post(
            &format!("/api/devices/{}/wifi/delete", fx.device_id),
            serde_json::json!({"ssid": "mockwifi"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    assert!(!fx.mock_received_cmd("delwf"), "{:?}", fx.mock_cmds());

    for body in [
        serde_json::json!({"confirm": true}),
        serde_json::json!({"confirm": true, "expected_instance_id": "old-instance"}),
    ] {
        let (status, _, _) = fx
            .post(&format!("/api/devices/{}/restart", fx.device_id), body)
            .await;
        assert!(matches!(
            status,
            StatusCode::BAD_REQUEST | StatusCode::CONFLICT
        ));
    }
    assert!(!fx.mock_received_cmd("restart"));

    // confirm 成功
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{}/restart", fx.device_id),
            serde_json::json!({"confirm": true, "expected_instance_id": instance}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    assert!(fx.mock_received_cmd("restart"), "{:?}", fx.mock_cmds());

    // slot restart：非法 slot 400，合法成功
    let (status, _, _) = fx
        .post(
            &format!("/api/devices/{}/slot/3/restart", fx.device_id),
            serde_json::json!({"confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = fx
        .post(
            &format!("/api/devices/{}/slot/2/restart", fx.device_id),
            serde_json::json!({"confirm": true, "slot": 1, "expected_instance_id": instance}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!fx.mock_received_cmd("slotrst"));
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{}/slot/2/restart", fx.device_id),
            serde_json::json!({"confirm": true, "slot": 2, "expected_instance_id": instance}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["slot"], 2);
    assert!(fx.mock_received_cmd("slotrst"), "{:?}", fx.mock_cmds());
}

#[tokio::test]
async fn business_failure_502_not_fake_success() {
    let fx = fixture().await;
    *fx.mock.fail_next_cmd.lock().unwrap() = Some("telhangup".to_string());
    let (status, v, raw) = fx
        .post(
            "/api/tel/hangup",
            serde_json::json!({"deviceId": fx.device_id}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{raw}");
    assert_ne!(v["ok"], true);
    assert!(v["detail"].as_str().unwrap_or("").contains("设备"), "{raw}");

    // 设备不存在 404，不假成功
    let (status, _, raw) = fx
        .post("/api/tel/hangup", serde_json::json!({"deviceId": 999999}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{raw}");
}

#[tokio::test]
async fn stat_card_and_http_log_redacted() {
    let fx = fixture().await;
    let (status, v, raw) = fx.get(&format!("/api/devices/{}/stat", fx.device_id)).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    assert_eq!(v["status"], "online");
    assert!(
        v["design_note"].as_str().unwrap_or("").contains("禁止批量"),
        "{raw}"
    );
    // stat 中的 ICCID/IMSI 脱敏（mock 假值尾号保留、全文不出现）
    assert!(
        !raw.contains("89860000000000000001"),
        "ICCID 全文泄漏: {raw}"
    );
    assert!(!raw.contains("460000000000001"), "IMSI 全文泄漏: {raw}");

    let (status, v, raw) = fx
        .get(&format!("/api/devices/{}/card?slot=1", fx.device_id))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    assert!(
        !raw.contains("89860000000000000001"),
        "ICCID 全文泄漏: {raw}"
    );
    assert!(raw.contains("****"), "应有脱敏标记: {raw}");

    for uri in [
        format!("/api/devices/{}/http-log/switch", fx.device_id),
        format!("/api/devices/{}/http-log/count", fx.device_id),
        format!("/api/devices/{}/http-log/0?kind=err", fx.device_id),
    ] {
        let (status, v, raw) = fx.get(&uri).await;
        assert_eq!(status, StatusCode::OK, "{uri} {raw}");
        assert_eq!(v["ok"], true, "{uri} {raw}");
        assert!(!raw.contains("mock-token"), "token 泄漏 {uri}: {raw}");
        assert!(!raw.contains("mock-pass"), "密码泄漏 {uri}: {raw}");
    }
    // index 非法 400，不发请求到设备
    let before = fx.mock_cmds().len();
    let (status, _, _) = fx
        .get(&format!("/api/devices/{}/http-log/abc", fx.device_id))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(fx.mock_cmds().len(), before);

    // http-log 读取已记审计
    let audit = fx.state.db.list_audit(50).unwrap();
    assert!(
        audit.iter().any(|a| a.action == "http_log_entry_read"),
        "{audit:?}"
    );
    assert!(audit
        .iter()
        .all(|a| !a.detail.contains("mock-token") && !a.detail.contains("mock-pass")));
}

#[tokio::test]
async fn batch_restart_missing_id_explicit_and_confirm_gate() {
    let fx = fixture().await;
    let instance = fx
        .state
        .db
        .get_device(fx.device_id)
        .unwrap()
        .unwrap()
        .instance_id;
    // 无 confirm 整批 400，mock 未收到 restart
    let (status, _, raw) = fx
        .post(
            "/api/devices/batch/restart",
            serde_json::json!({"device_ids": [fx.device_id, 999999]}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    assert!(!fx.mock_received_cmd("restart"), "{:?}", fx.mock_cmds());

    let (status, v, _) = fx
        .post(
            "/api/devices/batch/restart",
            serde_json::json!({"device_ids": [fx.device_id], "confirm": true,
                           "expected_instances": {(fx.device_id.to_string()): "stale"}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["results"][0]["ok"], false);
    assert!(!fx.mock_received_cmd("restart"));
    let (status, _, _) = fx
        .post(
            "/api/devices/batch/slot-restart",
            serde_json::json!({"device_ids": [fx.device_id], "confirm": true,
                           "expected_instances": {(fx.device_id.to_string()): instance}}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!fx.mock_received_cmd("slotrst"));

    // confirm 后：保序、缺失 id 显式 ok:false 设备不存在
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/restart",
            serde_json::json!({"device_ids": [999999, fx.device_id], "confirm": true, "expected_instances": {"999999": "removed-instance", (fx.device_id.to_string()): instance}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let results = v["results"].as_array().expect("results");
    assert_eq!(results.len(), 2, "{raw}");
    assert_eq!(results[0]["id"], 999999);
    assert_eq!(results[0]["ok"], false);
    assert_eq!(results[0]["error"], "设备不存在");
    assert_eq!(results[1]["id"], fx.device_id);
    assert_eq!(results[1]["ok"], true);
    assert_eq!(v["success_count"], 1);
    assert_eq!(v["failure_count"], 1);

    // 批量 slot-restart 同语义
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/slot-restart",
            serde_json::json!({"device_ids": [fx.device_id], "slot": 1, "confirm": true, "expected_instances": {(fx.device_id.to_string()): instance}}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["ok"], true);

    // 超上限整批 400
    let many: Vec<i64> = (1..=65).collect();
    let (status, _, raw) = fx
        .post(
            "/api/devices/batch/restart",
            serde_json::json!({"device_ids": many, "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
}

async fn replace_while_reading(fx: &Fixture, cmd: &str) {
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        while !fx.mock_received_cmd(cmd) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("device read started");
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute(
            "UPDATE devices SET instance_id='replacement', lastSeen=0 WHERE id=?1",
            [fx.device_id],
        )
        .unwrap();
}

#[tokio::test]
async fn wifi_delete_rejects_unbound_stale_and_midflight_replacements() {
    let fx = fixture().await;
    let uri = format!("/api/devices/{}/wifi/delete", fx.device_id);
    let instance = fx
        .state
        .db
        .get_device(fx.device_id)
        .unwrap()
        .unwrap()
        .instance_id;
    let body = serde_json::json!({"ssid":"mockwifi","confirm":true});
    assert_eq!(fx.post(&uri, body.clone()).await.0, StatusCode::BAD_REQUEST);
    let mut body = body;
    body["expected_instance_id"] = serde_json::json!("stale");
    assert_eq!(fx.post(&uri, body.clone()).await.0, StatusCode::CONFLICT);
    assert!(fx.mock.requests_snapshot().is_empty());
    body["expected_instance_id"] = serde_json::json!(instance);
    fx.mock.set_delay_ms(120);
    let ((status, _, _), ()) = tokio::join!(
        fx.post(&uri, body),
        replace_while_reading(&fx, "askwfstore")
    );
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(!fx.mock_received_cmd("delwf"));
    assert_eq!(fx.mock.wifi_store.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn http_log_reads_refresh_only_successful_responses_for_same_instance() {
    let fx = fixture().await;
    let id = fx.device_id;
    let clear = || {
        fx.state
            .db
            .0
            .lock()
            .unwrap()
            .execute(
                "UPDATE devices SET lastSeen=0,last_seen_source='' WHERE id=?1",
                [id],
            )
            .unwrap();
    };
    let device = || fx.state.db.get_device(id).unwrap().unwrap();
    for part in ["switch", "count", "0?kind=err", "1?kind=err"] {
        clear();
        let (status, v, raw) = fx.get(&format!("/api/devices/{id}/http-log/{part}")).await;
        assert_eq!(status, StatusCode::OK, "{raw}");
        if part == "1?kind=err" {
            assert_eq!(v["no_record"], true);
        }
        assert!(device().last_seen > 0, "{part}");
        assert_eq!(device().last_seen_source, "probe");
    }
    clear();
    let uri = format!("/api/devices/{id}/http-log/count");
    fx.mock.set_next_ctrl_response(
        "askhttplogcnt",
        serde_json::json!({"type":402,"subType":73,"code":200,"note":"failed"}),
    );
    assert_ne!(fx.get(&uri).await.0, StatusCode::OK);
    assert_eq!(device().last_seen, 0);
    fx.mock.requests.lock().unwrap().clear();
    fx.mock.set_delay_ms(120);
    let ((status, _, _), ()) =
        tokio::join!(fx.get(&uri), replace_while_reading(&fx, "askhttplogcnt"));
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(device().last_seen, 0);
}

#[tokio::test]
async fn hangup_rejects_a_sim_replaced_after_selection() {
    let fx = fixture().await;
    let instance = fx.state.db.get_device(fx.device_id).unwrap().unwrap().instance_id;
    fx.state.db.lock_conn().execute("UPDATE devices SET sim1number='13800000002' WHERE id=?1", [fx.device_id]).unwrap();
    let (status, _, raw) = fx.post("/api/tel/hangup", serde_json::json!({
        "deviceId":fx.device_id,"slot":1,"expected_instance_id":instance,
        "expected_number":"13800000001"
    })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{raw}");
    assert!(!fx.mock_received_cmd("telhangup"));
}

#[tokio::test]
async fn wifi_delete_refuses_case_ambiguous_networks() {
    let fx = fixture().await;
    let instance = fx.state.db.get_device(fx.device_id).unwrap().unwrap().instance_id;
    *fx.mock.wifi_store.lock().unwrap() = vec![
        ("Home".into(),"fixture-secret".into()),
        ("home".into(),"other-secret".into()),
    ];
    let (status,v,raw) = fx.post(
        &format!("/api/devices/{}/wifi/delete",fx.device_id),
        serde_json::json!({"ssid":"Home","confirm":true,"expected_instance_id":instance})
    ).await;
    assert_eq!(status,StatusCode::BAD_GATEWAY,"{raw}");
    assert_eq!(v["not_dispatched"],true);
    assert!(!fx.mock_received_cmd("delwf"));
    assert_eq!(fx.mock.wifi_store.lock().unwrap().len(),2);
}

#[tokio::test]
async fn physical_identity_conflict_quarantines_old_registration() {
    let fx=fixture().await;
    let id=fx.device_id;
    let dev=|| fx.state.db.get_device(id).unwrap().unwrap();
    let instance=dev().instance_id;
    fx.state.db.lock_conn().execute(
        "UPDATE devices SET sim1number='fixture-old',lastSeen=?2 WHERE id=?1",
        rusqlite::params![id, lvyou_smsweb_rust::db::now_ts()]
    ).unwrap();
    let original_contact=dev().last_seen;
    fx.mock.set_reported_dev_id(Some("fixture-replacement-B"));
    let uri=|part: &str| format!("/api/devices/{id}/{part}");
    // Stale UI selection fails before any device traffic.
    let (status,_,_)=fx.get(&format!("{}?expected_instance_id=stale",uri("stat"))).await;
    assert_eq!(status,StatusCode::CONFLICT);
    assert!(fx.mock.requests_snapshot().is_empty());
    // Same registration ID is not proof of the hardware on this IP.
    let (status,_,_)=fx.post(&uri("ping"),serde_json::json!({"expected_instance_id":instance})).await;
    assert_eq!(status,StatusCode::CONFLICT);
    assert_eq!(dev().last_seen,original_contact);
    assert_eq!(dev().last_seen_source,"identity_conflict");
    for part in ["detail","stat","card?slot=1","wifi/store","http-log/switch","http-log/count","http-log/0"] {
        let (status,_,raw)=fx.get(&uri(part)).await;
        assert_eq!(status,StatusCode::CONFLICT,"{part} {raw}");
    }
    assert_eq!(dev().sim1number,"fixture-old");
    assert_eq!(dev().instance_id,instance);
    let (status,_,raw)=fx.post(&uri("restart"),serde_json::json!({"expected_instance_id":instance,"confirm":true})).await;
    assert_eq!(status,StatusCode::CONFLICT,"{raw}");
    assert!(!fx.mock_received_cmd("restart"));
    // A legacy response without identity does not clear an observed conflict.
    fx.mock.set_reported_dev_id(None);
    assert_eq!(fx.post(&uri("ping"),serde_json::json!({})).await.0,StatusCode::CONFLICT);
    assert!(!fx.state.db.touch_push(id,&instance,lvyou_smsweb_rust::db::now_ts(),"heartbeat").unwrap());
    assert_eq!(dev().last_seen,original_contact);
    let (_,list,raw)=fx.get("/api/devices").await;
    assert_eq!(list["online_count"],0,"{raw}");
    assert_eq!(list["items"][0]["identity_conflict"],true);
    let (_,numbers,raw)=fx.get("/api/numbers").await;
    assert_eq!(numbers["items"][0]["available"],false,"{raw}");
    let (_,fleet,raw)=fx.get("/api/operations?status_only=true").await;
    assert_eq!(fleet["devices"][0]["online"],false,"{raw}");
    // A matching ordinary response cannot clear quarantine; a deliberate
    // rescan with the exact original hardware ID restores the same instance.
    fx.mock.set_reported_dev_id(Some("mockdev00001"));
    assert_eq!(fx.post(&uri("ping"),serde_json::json!({})).await.0,StatusCode::CONFLICT);
    let (status,start,raw)=fx.post("/api/scan/start",serde_json::json!({
        "cidr":"127.0.0.1/32","port":dev().port,"user":"admin","password":"mock-pass"
    })).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    let scan_id=start["scanId"].as_str().unwrap();
    let mut complete=false;
    for _ in 0..100 {
        let (_,result,_)=fx.get(&format!("/api/scan/status/{scan_id}")).await;
        if result["status"]=="done" {complete=true;break}
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }
    assert!(complete);
    assert_eq!(dev().instance_id,instance);
    let (status,v,raw)=fx.post(&uri("ping"),serde_json::json!({"expected_instance_id":instance})).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    assert_eq!(v["instance_id"],instance);
    assert_eq!(v["identity_verified"],true);
    assert_eq!(dev().last_seen_source,"probe");
    assert!(dev().last_seen>0);
}

#[tokio::test]
async fn legacy_identity_omission_and_exact_ssid_preserve_compatibility() {
    let fx=fixture().await;
    let id=fx.device_id;
    let instance=fx.state.db.get_device(id).unwrap().unwrap().instance_id;
    fx.mock.set_reported_dev_id(None);
    *fx.mock.current_wifi.lock().unwrap()=" Home ".into();
    let (status,v,raw)=fx.get(&format!("/api/devices/{id}/stat?expected_instance_id={instance}")).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    assert_eq!(v["identity_verified"],false);
    assert_eq!(v["instance_id"],instance);
    assert_eq!(v["parsed"]["current_wifi"]," Home ");
    let dev=fx.state.db.get_device(id).unwrap().unwrap();
    assert_eq!(dev.current_wifi," Home ");
    assert_eq!(lvyou_smsweb_rust::devices::decode_ssid("%20%20"),"  ");
    assert!(dev.last_seen>0);
}

#[tokio::test]
async fn cross_module_writes_reject_physical_replacement_before_dispatch() {
    let fx=fixture().await;
    let id=fx.device_id;
    let instance=fx.state.db.get_device(id).unwrap().unwrap().instance_id;
    let mut wifi=serde_json::json!({"device_ids":[id],"ssid":"new-network","pwd":"fixture-strong-pass","expected_instances":{(id.to_string()):instance}});
    let mut config=serde_json::json!({"device_ids":[id],"pattern":"dev1","replacement":"fixture-new","flags":"","expected_instances":{(id.to_string()):instance}});
    let (status,preview,raw)=fx.post("/api/devices/batch/wifi/preview",wifi.clone()).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    wifi["preview_id"]=preview["preview_id"].clone();
    let (status,preview,raw)=fx.post("/api/devices/batch/config/preview",config.clone()).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    assert_eq!(preview["previews"][0]["ok"],true,"{raw}");
    config["preview_id"]=preview["preview_id"].clone();
    fx.mock.set_reported_dev_id(Some("device-replacement"));
    let routes=[
        ("/api/sms/send-direct".to_string(),serde_json::json!({"deviceId":id,"slot":1,"phone":"13900000000","content":"synthetic test","client_request_id":"physical-mismatch","expected_instance_id":instance})),
        ("/api/tel/dial".into(),serde_json::json!({"deviceId":id,"slot":1,"phone":"13900000000","expected_instance_id":instance})),
        ("/api/tel/hangup".into(),serde_json::json!({"deviceId":id,"slot":1,"expected_instance_id":instance})),
        (format!("/api/devices/{id}/restart"),serde_json::json!({"confirm":true,"expected_instance_id":instance})),
        (format!("/api/devices/{id}/wifi/delete"),serde_json::json!({"ssid":"mockwifi","confirm":true,"expected_instance_id":instance})),
        (format!("/api/devices/{id}/sim"),serde_json::json!({"sim1":"13900000000","sim2":"","expected_instance_id":instance})),
        ("/api/devices/batch/ota/upgrade".into(),serde_json::json!({"device_ids":[id],"confirm":true,"expected_instances":{(id.to_string()):instance}})),
        ("/api/devices/batch/wifi".into(),wifi),
        ("/api/devices/batch/config/write".into(),config),
        ("/api/devices/batch/forward".into(),serde_json::json!({"device_ids":[id],"confirm":true,"expected_instances":{(id.to_string()):instance},"forwardUrl":"https://example.invalid/fixture","notifyUrl":""})),
    ];
    for (path,body) in routes {
        // Start each route in a previously unaware registration, so this
        // exercises the actual hardware evidence, not simply the quarantine.
        fx.state.db.lock_conn().execute(
            "UPDATE devices SET last_seen_source='probe',lastSeen=?2,sim1number='13800000001' WHERE id=?1",
            rusqlite::params![id,lvyou_smsweb_rust::db::now_ts()]
        ).unwrap();
        fx.mock.requests.lock().unwrap().clear();
        let (status,v,raw)=fx.post(&path,body).await;
        assert!(status.is_client_error() || status.is_server_error() || v["results"][0]["ok"]==false,
            "{path} {status} {raw}");
        assert_eq!(fx.state.db.get_device(id).unwrap().unwrap().last_seen_source,"identity_conflict",
            "{path} did not evaluate actual hardware identity; {status} {raw}");
        for r in fx.mock.requests_snapshot() {
            assert!(!["a=sendsms","cmd=teldial","cmd=telhangup","cmd=restart","cmd=delwf","a=updatePhnum","a=updOtaOnline","a=apadd","a=updateProf"].iter().any(|command|r.query.contains(command))
                && r.path!="/saveForwardConfig","{path}: mutating request present {r:?}");
        }
    }
    assert_eq!(fx.mock.sms_count(),0);
    assert!(fx.mock.dial_log.lock().unwrap().is_empty());
}
