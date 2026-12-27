//! 阶段2 C路集成测试：批量配置 + 转发。
//! 自建迷你假设备（mock_device.rs 归 B 路，不动）：
//! - 首请求无 Authorization -> 401 + WWW-Authenticate Digest realm="asyncesp"，
//! 带 Digest 头放行（不校验 response 摘要，与真机差异见报告）。
//! - POST /mgr?a=getHtmlData_propfMgr -> {success:true,data:{PROPF:<配置>}}
//! - POST /mgr?a=updateProf form hidden*+propf -> 存配置，200 {success:true}
//! - GET /mgr -> 200（istargetdevice 探测）
//! - POST /saveForwardConfig -> 存 form，状态码可注入失败
//! - 失败注入：写后回读污染一次（触发回滚）、第二次写起失败（回滚失败）

use axum::body::Body;
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::ctrl::pct_decode;
use lvyou_smsweb_rust::devices::NewDevice;
use lvyou_smsweb_rust::{build_app, AppState};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-stage2c";
const SAMPLE_CONFIG: &str = "{\"wps\":\"wifi-secret-123\",\"uip\":\"192.168.1.1\",\"name\":\"dev1\",\"smtpPassword\":\"smtp-secret-456\",\"forwardUrl\":\"https://example.com/hook?token=abc123\"}\n~~--==~~--==\nold-template";

// ---------- 迷你假设备 ----------

#[derive(Default)]
struct FakeState {
    config: Mutex<String>,
    forward_form: Mutex<Option<Vec<(String, String)>>>,
    forward_status: Mutex<u16>,
    forward_response: Mutex<Option<String>>,
    forward_persist_override: Mutex<Option<String>>,
    next_write_config: Mutex<Option<String>>,
    next_write_response: Mutex<Option<String>>,
    corrupt_after_next_write: Mutex<bool>,
    corrupt_next_read: Mutex<bool>,
    write_count: Mutex<u32>,
    fail_write_from: Mutex<Option<u32>>,
}

#[derive(Clone)]
struct FakeDevice {
    state: Arc<FakeState>,
    port: u16,
}

fn parse_form(body: &str) -> Vec<(String, String)> {
    body.split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (pct_decode(k), pct_decode(v))
        })
        .collect()
}

fn digest_guard(headers: &HeaderMap) -> Option<Response> {
    let ok = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.starts_with("Digest "))
        .unwrap_or(false);
    if ok {
        None
    } else {
        Some(
(
StatusCode::UNAUTHORIZED,
[(
header::WWW_AUTHENTICATE,
"Digest realm=\"asyncesp\", nonce=\"testnonce123\", qop=\"auth\", algorithm=MD5",
)],
"auth required",
)
.into_response(),
)
    }
}

async fn fake_mgr_get(headers: HeaderMap) -> Response {
    if let Some(r) = digest_guard(&headers) {
        return r;
    }
    (StatusCode::OK, Json(json!({"success": true}))).into_response()
}

async fn fake_mgr_post(
    State(st): State<Arc<FakeState>>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if let Some(r) = digest_guard(&headers) {
        return r;
    }
    match q.get("a").map(|s| s.as_str()) {
        Some("getHtmlData_propfMgr") => {
            let mut cfg = st.config.lock().unwrap().clone();
            {
                let mut corrupt = st.corrupt_next_read.lock().unwrap();
                if *corrupt {
                    *corrupt = false;
                    cfg.push_str("\nCORRUPTED-READBACK");
                }
            }
            (
                StatusCode::OK,
                Json(json!({"success": true, "data": {"PROPF": cfg}})),
            )
                .into_response()
        }
        Some("updateProf") => {
            let form = parse_form(&body);
            let propf = form
                .iter()
                .find(|(k, _)| k == "propf")
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            let n = {
                let mut c = st.write_count.lock().unwrap();
                *c += 1;
                *c
            };
            if let Some(from) = *st.fail_write_from.lock().unwrap() {
                if n >= from {
                    return (StatusCode::INTERNAL_SERVER_ERROR, "write failed").into_response();
                }
            }
            *st.config.lock().unwrap() = st.next_write_config.lock().unwrap().take().unwrap_or(propf);
            {
                let mut arm = st.corrupt_after_next_write.lock().unwrap();
                if *arm {
                    *arm = false;
                    *st.corrupt_next_read.lock().unwrap() = true;
                }
            }
            if let Some(response)=st.next_write_response.lock().unwrap().take() {
                return (StatusCode::OK,response).into_response();
            }
            (StatusCode::OK, Json(json!({"success": true}))).into_response()
        }
        _ => (StatusCode::NOT_FOUND, "unknown action").into_response(),
    }
}

async fn fake_forward(
    State(st): State<Arc<FakeState>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if let Some(r) = digest_guard(&headers) {
        return r;
    }
    *st.forward_form.lock().unwrap() = Some(parse_form(&body));
    let status = *st.forward_status.lock().unwrap();
    let status = if status == 0 { 200 } else { status };
    if let Some(cfg) = st.forward_persist_override.lock().unwrap().take() {
        *st.config.lock().unwrap() = cfg;
    }
    if let Some(response) = st.forward_response.lock().unwrap().take() {
        return (StatusCode::from_u16(status).unwrap(), response).into_response();
    }
    (
        StatusCode::from_u16(status).unwrap(),
        Json(json!({"success": status == 200})),
    )
        .into_response()
}

async fn spawn_fake(config: &str) -> FakeDevice {
    spawn_fake_on(config, "0.0.0.0:0").await
}

async fn spawn_fake_on(config: &str, bind: &str) -> FakeDevice {
    let state = Arc::new(FakeState {
        config: Mutex::new(config.to_string()),
        ..Default::default()
    });
    let app = Router::new()
        .route("/mgr", get(fake_mgr_get).post(fake_mgr_post))
        .route("/saveForwardConfig", post(fake_forward))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    FakeDevice { state, port }
}

impl FakeDevice {
    fn config(&self) -> String {
        self.state.config.lock().unwrap().clone()
    }
    fn forward_form(&self) -> Vec<(String, String)> {
        self.state
            .forward_form
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_default()
    }
}

// ---------- Fixture ----------

struct Fixture {
    app: Router,
    state: Arc<AppState>,
    cookie: String,
    csrf: String,
    next_ip: u8,
}

async fn fixture() -> Fixture {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-stage2c-test-{}-{n}", std::process::id()));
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
        cookie,
        csrf,
        next_ip: 1,
    }
}

impl Fixture {
    /// 插入一台指向假设备的记录（127.0.0.x 区分 unique ip）。
    fn add_device(&mut self, fake: &FakeDevice) -> i64 {
        self.add_device_ip(fake, "127.0.0.1")
    }

    fn add_device_ip(&mut self, fake: &FakeDevice, ip: &str) -> i64 {
        let ip = ip.to_string();
        self.next_ip += 1;
        self.state
            .db
            .insert_device(&NewDevice {
                dev_id: format!("fake-{ip}"),
                grp: "auto".into(),
                ip,
                port: fake.port as i64,
                mac: format!("aa:bb:cc:dd:ee:{:02x}", self.next_ip),
                user: "admin".into(),
                passwd: "mock-pass".into(),
                alias: "fake".into(),
            })
            .expect("insert device")
    }

    async fn post(&self, uri: &str, body: Value) -> (StatusCode, Value, String) {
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
        let v = serde_json::from_str(&raw).unwrap_or(Value::Null);
        (status, v, raw)
    }

    async fn post_no_auth(&self, uri: &str, body: Value) -> (StatusCode, Value, String) {
        let (status, _, raw) = send(
            &self.app,
            req(Method::POST, uri, Some(body.to_string()), None, None),
        )
        .await;
        let v = serde_json::from_str(&raw).unwrap_or(Value::Null);
        (status, v, raw)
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

// ---------- 测试 ----------

#[tokio::test]
async fn unauthenticated_401() {
    let fx = fixture().await;
    for uri in [
        "/api/devices/batch/config/read",
        "/api/devices/batch/config/preview",
        "/api/devices/batch/config/write",
        "/api/devices/batch/config/preset/preview",
        "/api/devices/batch/config/preset/write",
        "/api/devices/batch/forward",
        "/api/devices/batch/enhanced-forward",
    ] {
        let (status, v, _) = fx.post_no_auth(uri, json!({"device_ids": [1]})).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri} body={v}");
        assert!(v.get("detail").is_some(), "{uri} 应带 detail: {v}");
    }
}

#[tokio::test]
async fn read_redacts_by_default_and_reveal_needs_confirm() {
    let mut fx = fixture().await;
    let fake = spawn_fake(SAMPLE_CONFIG).await;
    let id = fx.add_device(&fake);

    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/config/read",
            json!({"device_ids": [id, 9999]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let configs = v["configs"].as_array().unwrap();
    assert_eq!(configs.len(), 2, "缺失 id 显式逐台: {raw}");
    assert_eq!(configs[0]["ok"], json!(true));
    assert_eq!(configs[0]["redacted"], json!(true));
    for secret in ["wifi-secret-123", "smtp-secret-456", "abc123"] {
        assert!(!raw.contains(secret), "打码后不应含 {secret}: {raw}");
    }
    assert!(configs[0]["config"].as_str().unwrap().contains("dev1"));
    assert_eq!(configs[1]["ok"], json!(false));
    assert_eq!(configs[1]["error"], json!("设备不存在"));

    // reveal 无 confirm -> 400
    let (status, v, _) = fx
        .post(
            "/api/devices/batch/config/read",
            json!({"device_ids": [id], "reveal": true}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");

    // reveal + confirm -> 原文
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/config/read",
            json!({"device_ids": [id], "reveal": true, "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["configs"][0]["redacted"], json!(false));
    assert!(v["configs"][0]["config"]
        .as_str()
        .unwrap()
        .contains("wifi-secret-123"));
}

#[tokio::test]
async fn preview_lookahead_hits_and_write_flow() {
    let mut fx = fixture().await;
    let fake = spawn_fake(SAMPLE_CONFIG).await;
    let id = fx.add_device(&fake);
    // 环视正则（fancy-regex 兜底）：name 值 dev<数字> 中的 dev -> node
    let pattern = "(?<=\"name\":\")dev(?=\\d)";

    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({"device_ids": [id], "pattern": pattern, "replacement": "node", "flags": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let preview_id = v["preview_id"].as_str().unwrap().to_string();
    let p = &v["previews"][0];
    assert_eq!(p["ok"], json!(true), "{raw}");
    assert_eq!(p["changed"], json!(true));
    assert_eq!(p["hits"], json!(1), "命中数: {raw}");
    assert!(p["replaced"].as_str().unwrap().contains("node1"));
    assert!(!raw.contains("wifi-secret-123"), "预览打码: {raw}");

    // 无 preview_id 写入 -> 400
    let (status, v, _) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({"device_ids": [id], "pattern": pattern, "replacement": "node", "flags": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");

    // 快照不一致（replacement 被改）-> 409，且快照不被消费
    let (status, v, _) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({"device_ids": [id], "pattern": pattern, "replacement": "evil",
"flags": "", "preview_id": preview_id}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{v}");
    assert!(fake.config().contains("dev1"), "不一致时不得写入");

    // 模式串扰：regex 预览拿去 preset 写 -> 409
    let (status, v, _) = fx
        .post(
            "/api/devices/batch/config/preset/write",
            json!({"device_ids": [id], "preset": "clean_message_templates",
"preview_id": preview_id}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{v}");

    // 正常写入 -> 回读一致
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({"device_ids": [id], "pattern": pattern, "replacement": "node",
"flags": "", "preview_id": preview_id}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let r = &v["results"][0];
    assert_eq!(r["ok"], json!(true), "{raw}");
    assert_eq!(r["changed"], json!(true));
    assert!(r["snapshot_id"].as_i64().unwrap() > 0);
    assert!(
        fake.config().contains("\"name\":\"node1\""),
        "设备配置已更新: {}",
        fake.config()
    );
    assert!(
        fake.config().contains("wifi-secret-123"),
        "密钥字段未被打码写坏"
    );

    // preview_id 一次性：重放 -> 409
    let (status, v, _) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({"device_ids": [id], "pattern": pattern, "replacement": "node",
"flags": "", "preview_id": preview_id}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{v}");
}

#[tokio::test]
async fn write_readback_mismatch_rolls_back_and_reports() {
    let mut fx = fixture().await;
    let fake = spawn_fake(SAMPLE_CONFIG).await;
    let id = fx.add_device(&fake);
    let pattern = "(?<=\"name\":\")dev(?=\\d)";

    let (_, v, _) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({"device_ids": [id], "pattern": pattern, "replacement": "node", "flags": ""}),
        )
        .await;
    let preview_id = v["preview_id"].as_str().unwrap().to_string();
    // 注入：下一次写后的首次回读被污染
    *fake.state.corrupt_after_next_write.lock().unwrap() = true;

    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({"device_ids": [id], "pattern": pattern, "replacement": "node",
"flags": "", "preview_id": preview_id}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let r = &v["results"][0];
    assert_eq!(r["ok"], json!(false), "回读不一致不得假成功: {raw}");
    assert_eq!(r["rollback"], json!("ok"), "{raw}");
    assert_eq!(r["rolled_back"], json!(true));
    assert!(r["error"].as_str().unwrap().contains("回滚"), "{raw}");
    assert_eq!(fake.config(), SAMPLE_CONFIG, "已回滚原配置");
}

#[tokio::test]
async fn write_rollback_failure_is_reported() {
    let mut fx = fixture().await;
    let fake = spawn_fake(SAMPLE_CONFIG).await;
    let id = fx.add_device(&fake);
    let pattern = "(?<=\"name\":\")dev(?=\\d)";

    let (_, v, _) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({"device_ids": [id], "pattern": pattern, "replacement": "node", "flags": ""}),
        )
        .await;
    let preview_id = v["preview_id"].as_str().unwrap().to_string();
    *fake.state.corrupt_after_next_write.lock().unwrap() = true;
    // 第 1 次写成功（触发污染回读），第 2 次写（回滚）起失败
    *fake.state.fail_write_from.lock().unwrap() = Some(2);

    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({"device_ids": [id], "pattern": pattern, "replacement": "node",
"flags": "", "preview_id": preview_id}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let r = &v["results"][0];
    assert_eq!(r["ok"], json!(false), "{raw}");
    assert_eq!(r["rollback"], json!("failed"), "{raw}");
    assert_eq!(r["rolled_back"], json!(false));
    let err = r["error"].as_str().unwrap();
    assert!(
        err.contains("回滚失败") && err.contains("人工处理"),
        "{raw}"
    );
    assert!(r["snapshot_id"].as_i64().unwrap() > 0);
}

#[tokio::test]
async fn preset_preview_and_write() {
    let mut fx = fixture().await;
    let fake = spawn_fake(SAMPLE_CONFIG).await;
    let id = fx.add_device(&fake);

    // 未知预设逐台失败
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/config/preset/preview",
            json!({"device_ids": [id], "preset": "nope"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["previews"][0]["ok"], json!(false));
    assert_eq!(v["previews"][0]["error"], json!("未知配置预设"));

    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/config/preset/preview",
            json!({"device_ids": [id], "preset": "clean_message_templates"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let preview_id = v["preview_id"].as_str().unwrap().to_string();
    let p = &v["previews"][0];
    assert_eq!(p["ok"], json!(true), "{raw}");
    assert_eq!(p["changed"], json!(true));
    assert!(p["replaced"].as_str().unwrap().contains(""));
    assert!(!raw.contains("wifi-secret-123"), "预设预览打码: {raw}");

    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/config/preset/write",
            json!({"device_ids": [id], "preset": "clean_message_templates",
"preview_id": preview_id}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["ok"], json!(true), "{raw}");
    let cfg = fake.config();
    assert!(cfg.contains(""), "模板已写入");
    assert!(cfg.contains("wifi-secret-123"), "主配置保留");
    assert!(!cfg.contains("old-template"), "旧模板被替换");
}

#[tokio::test]
async fn forward_success_failure_per_device_and_validation() {
    let mut fx = fixture().await;
    let fake_ok = spawn_fake(SAMPLE_CONFIG).await;
    // 本机回环仅 127.0.0.1 可达（127.0.0.2 实测不通），第二台走 IPv6 ::1
    let fake_bad = spawn_fake_on(SAMPLE_CONFIG, "[::1]:0").await;
    *fake_bad.state.forward_status.lock().unwrap() = 500;
    let id_ok = fx.add_device(&fake_ok);
    let id_bad = fx.add_device_ip(&fake_bad, "::1");

    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/forward",
            json!({"device_ids": [id_ok, id_bad, 9999], "confirm": true,
"expected_instances": {(id_ok.to_string()):fx.state.db.get_device(id_ok).unwrap().unwrap().instance_id,(id_bad.to_string()):fx.state.db.get_device(id_bad).unwrap().unwrap().instance_id,"9999":"old-instance"},
"forwardUrl": "https://hooks.example.com/sms?token=tok123",
"notifyUrl": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let results = v["results"].as_array().unwrap();
    assert_eq!(results.len(), 3, "逐台含缺失: {raw}");
    assert_eq!(results[0]["ok"], json!(true), "{raw}");
    assert_eq!(results[0]["status"], json!("ok"));
    assert_eq!(results[0]["confirmation"], json!("device_response"), "{raw}");
    assert!(results[0].get("verified").is_none(), "accepted does not mean readback verified: {raw}");
    assert_eq!(results[0]["http_status"], json!(200));
    assert_eq!(results[1]["ok"], json!(false), "{raw}");
    assert_eq!(results[1]["status"], json!("failed"), "{raw}");
    assert_eq!(results[1]["http_status"], json!(500), "{raw}");
    assert_eq!(results[2]["ok"], json!(false));
    assert_eq!(results[2]["error"], json!("设备不存在"));
    // 设备收到 form：method=99 + forwardUrl 原样（密钥下发到设备本身）
    let form = fake_ok.forward_form();
    assert!(form.contains(&("method".into(), "99".into())), "{form:?}");
    assert!(
        form.iter()
            .any(|(k, v)| k == "forwardUrl" && v.contains("tok123")),
        "{form:?}"
    );

    // URL 校验：非 http/https、含 userinfo -> 400 不下发
    for bad in [
        "ftp://example.com/x",
        "https://user:pass@example.com/x",
        "not a url",
    ] {
        let (status, v, _) = fx
            .post(
                "/api/devices/batch/forward",
                json!({"device_ids": [id_ok], "expected_instances":{(id_ok.to_string()):fx.state.db.get_device(id_ok).unwrap().unwrap().instance_id},"confirm": true, "forwardUrl": bad, "notifyUrl": ""}),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad} -> {v}");
    }

    // enhanced-forward：method 13 映射 webhook + sign key（v5.2.1 必须先预览）
    let enhanced_payload = json!({"device_ids": [id_ok], "forward_method": "13",
"webhookUrl1": "https://example.com/wh",
"signKey1": "sign-secret-1"});
    let (status, preview, raw) = fx
        .post(
            "/api/devices/batch/enhanced-forward/preview",
            enhanced_payload.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let mut enhanced_exec = enhanced_payload.clone();
    enhanced_exec["preview_id"] = preview["preview_id"].clone();
    let (status, v, raw) = fx
        .post("/api/devices/batch/enhanced-forward", enhanced_exec)
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["ok"], json!(true), "{raw}");
    assert!(!raw.contains("sign-secret-1"), "响应不回显密钥: {raw}");
    let form = fake_ok.forward_form();
    assert!(form.contains(&("method".into(), "13".into())), "{form:?}");
    assert!(
        form.contains(&("WDF_CWH_URL1".into(), "https://example.com/wh".into())),
        "{form:?}"
    );
    assert!(
        form.contains(&("WDF_SIGN_KEY1".into(), "sign-secret-1".into())),
        "{form:?}"
    );

    // 未知 method -> 400（原版落 else 分支，此处白名单拒绝）
    let (status, v, _) = fx
        .post(
            "/api/devices/batch/enhanced-forward",
            json!({"device_ids": [id_ok], "forward_method": "77",
"forwardUrl": "https://example.com/x"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");

    // 缺 forward_method -> 400
    let (status, v, _) = fx
        .post(
            "/api/devices/batch/enhanced-forward",
            json!({"device_ids": [id_ok]}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
}

#[tokio::test]
async fn batch_limit_64() {
    let fx = fixture().await;
    let ids: Vec<i64> = (1..=65).collect();
    for uri in [
        "/api/devices/batch/config/read",
        "/api/devices/batch/forward",
        "/api/devices/batch/enhanced-forward",
    ] {
        let (status, v, _) = fx
            .post(
                uri,
                json!({"device_ids": ids, "forward_method": "99",
"forwardUrl": "https://example.com/x"}),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri} -> {v}");
        assert!(v["detail"].as_str().unwrap().contains("64"), "{uri} {v}");
    }
    // 空 device_ids -> 400 device_ids required（原版文案）
    let (status, v, _) = fx
        .post("/api/devices/batch/config/read", json!({"device_ids": []}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(v["detail"], json!("device_ids required"));
}

#[tokio::test]
async fn backup_restore_identity_confirmation_and_readback() {
    let mut fx = fixture().await;
    let fake = spawn_fake_on(SAMPLE_CONFIG,"127.0.0.1:0").await;
    let id = fx.add_device(&fake);
    let args = json!({"device_id":id,"expected_instance_id":fx.state.db.get_device(id).unwrap().unwrap().instance_id});
    let (s, v, raw) = fx.post("/api/config/backups/create",args.clone()).await;
    assert_eq!(s,StatusCode::OK,"{raw}");
    let sid = v["snapshot_id"].as_i64().unwrap();
    let mut restore = json!({"device_id":id,"snapshot_id":sid,"expected_instance_id":args["expected_instance_id"]});
    let path = "/api/config/backups/restore";
    assert_eq!(fx.post(path,restore.clone()).await.0,StatusCode::BAD_REQUEST);
    restore["confirm"]=json!(true);
    let second=SAMPLE_CONFIG.replace("dev1","node1");
    *fake.state.config.lock().unwrap()=second.clone();
    let (s,v,raw)=fx.post(path,restore.clone()).await;
    assert_eq!(s,StatusCode::OK,"{raw}");
    assert_eq!(fake.config(),SAMPLE_CONFIG);
    assert!(!raw.contains("wifi-secret"));
    let back=v["snapshot_id"].as_i64().unwrap();
    for invalid in [json!(null), json!("bad"), json!(0), json!(-1)] {
        let mut query = args.clone();
        query["before"] = invalid;
        assert_eq!(fx.post("/api/config/backups/list", query).await.0, StatusCode::BAD_REQUEST);
    }
    let mut query = args.clone();
    query["before"] = json!(back);
    let (_, older, _) = fx.post("/api/config/backups/list", query).await;
    assert_eq!(older["items"][0]["id"], sid);
    let (_,list,text)=fx.post("/api/config/backups/list",args).await;
    assert_eq!(list["items"][0]["id"],back);
    assert_eq!(list["items"][0]["kind"],"restore");
    assert_eq!(list["items"][1]["kind"],"manual");
    assert!(!text.contains("wifi-secret"));
    restore["snapshot_id"]=json!(back);
    *fake.state.corrupt_after_next_write.lock().unwrap()=true;
    let (s,err,_)=fx.post(path,restore.clone()).await;
    assert_eq!(s,StatusCode::BAD_GATEWAY);
    assert!(err["snapshot_id"].as_i64().is_some());
    assert_eq!(err["rollback"],"ok");
    assert_eq!(fake.config(),SAMPLE_CONFIG);
    assert_eq!(fx.post(path,restore.clone()).await.0,StatusCode::OK);
    assert_eq!(fake.config(),second);
    fx.state.db.0.lock().unwrap().execute("UPDATE devices SET instance_id='replacement' WHERE id=?1",[id]).unwrap();
    restore["snapshot_id"]=json!(sid);
    assert_eq!(fx.post(path,restore).await.0,StatusCode::CONFLICT);
    assert_eq!(fake.config(),second);
}

#[tokio::test]
async fn review_restore_no_template() {
    let mut fx = fixture().await;
    let fake = spawn_fake_on(SAMPLE_CONFIG.lines().next().unwrap(),"127.0.0.1:0").await;
    let id = fx.add_device(&fake);
    let args = json!({"device_id":id,"expected_instance_id":fx.state.db.get_device(id).unwrap().unwrap().instance_id});
    let (s,v,raw)=fx.post("/api/config/backups/create",args.clone()).await;
    assert_eq!(s,StatusCode::OK,"{raw}");
    let sid = v["snapshot_id"].as_i64().unwrap();
    *fake.state.config.lock().unwrap()=SAMPLE_CONFIG.to_owned();
    let (_,list,_)=fx.post("/api/config/backups/list",args).await;
    assert_eq!(list["items"][0]["restorable"],true);
    let (s,_,raw)=fx.post("/api/config/backups/restore",json!({"device_id":id,"snapshot_id":sid,"confirm":true,"expected_instance_id":fx.state.db.get_device(id).unwrap().unwrap().instance_id})).await;
    assert_eq!(s,StatusCode::OK,"{raw}");
}

#[tokio::test]
async fn compare_before_restore_hides_values_and_detects_changes() {
    let mut fx = fixture().await;
    let fake = spawn_fake_on(SAMPLE_CONFIG,"127.0.0.1:0").await;
    let id = fx.add_device(&fake);
    let (_,created,_) = fx.post("/api/config/backups/create",json!({"device_id":id,"expected_instance_id":fx.state.db.get_device(id).unwrap().unwrap().instance_id})).await;
    let mut req=json!({"device_id":id,"snapshot_id":created["snapshot_id"],"expected_instance_id":fx.state.db.get_device(id).unwrap().unwrap().instance_id});
    let live=r#"{"wps":"current-setting","uip":"192.168.1.1","extra":123}"#;
    *fake.state.config.lock().unwrap()=live.to_owned();
    let (s,diff,raw)=fx.post("/api/config/backups/compare",req.clone()).await;
    assert_eq!(s,StatusCode::OK,"{raw}");
    assert_eq!(diff["templates"],"added");
    assert_eq!(diff["modified"],json!(["wps"]));
    assert_eq!(diff["removed"],json!(["extra"]));
    assert!(diff["added"].as_array().unwrap().contains(&json!("name")));
    for val in ["old-template","wifi-secret","current-setting","192.168.1.1"] {assert!(!raw.contains(val));}
    assert_eq!(fake.config(),live);
    req["confirm"]=json!(true);
    req["revision"]=diff["revision"].clone();
    let edited=live.replace("123","456");
    *fake.state.config.lock().unwrap()=edited.clone();
    assert_eq!(fx.post("/api/config/backups/restore",req).await.0,StatusCode::CONFLICT);
    assert_eq!(fake.config(),edited);
}

#[tokio::test]
async fn regex_preview_rejects_when_raw_spacing_changes_unpreviewed_field() {
    let mut fx = fixture().await;
    let original = r#"{"wps":"wifi-fixture","uip":"192.168.1.1","mode":"on","label": "x"}"#;
    let fake = spawn_fake_on(original,"127.0.0.1:0").await;
    let id = fx.add_device(&fake);
    let mut body = json!({"device_ids":[id],"pattern":r#"on|(?<=: ")x"#,"replacement":"new","flags":""});
    let (status, preview, raw) = fx.post("/api/devices/batch/config/preview",body.clone()).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    assert_eq!(preview["previews"][0]["ok"],false,"{raw}");
    assert!(!raw.contains("wifi-fixture"));
    body["preview_id"]=preview["preview_id"].clone();
    let (status, result, raw) = fx.post("/api/devices/batch/config/write",body).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    assert_eq!(result["results"][0]["ok"],false,"{raw}");
    assert_eq!(fake.config(),original);
}

#[tokio::test]
async fn stale_selected_instances_reject_forward_and_backup_and_preview() {
    let mut fx = fixture().await;
    let fake = spawn_fake_on(SAMPLE_CONFIG,"127.0.0.1:0").await;
    let id = fx.add_device(&fake);
    let old = fx.state.db.get_device(id).unwrap().unwrap().instance_id;
    let mut args = json!({"device_id":id,"expected_instance_id":old});
    let (status, result, raw) = fx.post("/api/config/backups/create",args.clone()).await;
    assert_eq!(status, StatusCode::OK,"{raw}");
    args["snapshot_id"] = result["snapshot_id"].clone();
    args["confirm"] = json!(true);
    // Same numeric id, different physical instance. No stale action may touch it.
    fx.state.db.0.lock().unwrap().execute("UPDATE devices SET instance_id='replacement' WHERE id=?1",[id]).unwrap();
    for path in ["list","create","compare","restore"] {
        assert_eq!(fx.post(&format!("/api/config/backups/{path}"),args.clone()).await.0,StatusCode::CONFLICT);
    }
    let forward = json!({"device_ids":[id],"expected_instances":{(id.to_string()):old},"confirm":true,
        "forwardUrl":"https://example.com/new","notifyUrl":""});
    assert_eq!(fx.post("/api/devices/batch/forward",forward).await.0,StatusCode::CONFLICT);
    assert!(fake.forward_form().is_empty());
    let config = json!({"device_ids":[id],"expected_instances":{(id.to_string()):old},"pattern":"dev1","replacement":"node1"});
    assert_eq!(fx.post("/api/devices/batch/config/preview",config.clone()).await.0,StatusCode::CONFLICT);
    assert_eq!(fx.post("/api/devices/batch/config/read",config).await.0,StatusCode::CONFLICT);
    assert_eq!(fake.config(),SAMPLE_CONFIG);
    let no_identity = json!({"device_ids":[id],"confirm":true,"forwardUrl":"https://example.com/new"});
    assert_eq!(fx.post("/api/devices/batch/forward",no_identity).await.0,StatusCode::BAD_REQUEST);
    assert_eq!(fx.post("/api/config/backups/create",json!({"device_id":id})).await.0,StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn regex_preview_does_not_silently_edit_quoted_or_compound_secrets() {
    let mut fx = fixture().await;
    // Raw regex hits the secret suffix; masked regex instead hits the mask.
    // Both would produce the same displayed change, so the guard must compare
    // the exact hidden credential ranges (not only visible candidate hashes).
    let original = r#"{"wps":"wifi-keep","uip":"192.168.1.1","name":"old","note":"bot_token='foo \"bar'"}"#;
    let fake = spawn_fake_on(original, "127.0.0.1:0").await;
    let id = fx.add_device(&fake);
    let mut body = json!({"device_ids":[id],"pattern":r#"bar(?=')|\*{3}(?=')|old"#,"replacement":"new","flags":""});
    let (status, preview, raw) = fx.post("/api/devices/batch/config/preview",body.clone()).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    assert_eq!(preview["previews"][0]["ok"],false,"{raw}");
    assert!(preview["previews"][0]["error"].as_str().unwrap_or("").contains("敏感"),"{raw}");
    assert!(!raw.contains("foo"));
    body["preview_id"]=preview["preview_id"].clone();
    let (status, result, raw)=fx.post("/api/devices/batch/config/write",body).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    assert_eq!(result["results"][0]["ok"],false,"{raw}");
    assert_eq!(fake.config(),original);
}

#[tokio::test]
async fn regex_preview_rejects_duplicate_json_keys() {
    let mut fx = fixture().await;
    let original = r#"{"wps":"wifi-keep","uip":"192.168.1.1","name":"old","label":"second","name":"current"}"#;
    let fake = spawn_fake_on(original,"127.0.0.1:0").await;
    let id = fx.add_device(&fake);
    let (status, preview, raw)=fx.post("/api/devices/batch/config/preview",json!({"device_ids":[id],"pattern":"current","replacement":"new","flags":""})).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    assert_eq!(preview["previews"][0]["ok"],false,"{raw}");
    assert!(preview["previews"][0]["error"].as_str().unwrap_or("").contains("重复字段"),"{raw}");
    assert_eq!(fake.config(),original);
}


// 5.9.0 post-5.8 regressions: real route + isolated fake device/SQLite only.
#[tokio::test]
async fn malformed_and_duplicate_config_never_leak_on_default_read() {
    let mut fx = fixture().await;
    let fake = spawn_fake(r#"{"wps":"SYNTHETIC_WIFI_SECRET","uip":"192.168.1.1","signKey1":"SYNTHETIC_SIGNATURE_SECRET",}"#).await;
    let id = fx.add_device(&fake);
    for cfg in [
        r#"{"wps":"SYNTHETIC_WIFI_SECRET","uip":"192.168.1.1","signKey1":"SYNTHETIC_SIGNATURE_SECRET",}"#,
        r#"{"wps":"SYNTHETIC_WIFI_SECRET","uip":"192.168.1.1","signKey1":"SYNTHETIC_SIGNATURE_SECRET","wps":"OTHER"}"#,
        r#"{"wps":"SYNTHETIC_WIFI_SECRET","uip":"192.168.1.1","nested":{"name":"a","name":"b"},"signKey1":"SYNTHETIC_SIGNATURE_SECRET"}"#,
    ] {
        *fake.state.config.lock().unwrap() = cfg.into();
        let (status, result, raw) = fx.post("/api/devices/batch/config/read", json!({"device_ids":[id]})).await;
        assert_eq!(status, StatusCode::OK, "{raw}");
        assert_eq!(result["configs"][0]["ok"], false, "{raw}");
        assert!(result["configs"][0].get("config").is_none(), "{raw}");
        for secret in ["SYNTHETIC_WIFI_SECRET","SYNTHETIC_SIGNATURE_SECRET"] {
            assert!(!raw.contains(secret), "{raw}");
        }
        // Existing explicitly-confirmed diagnostic path still delivers the raw string.
        let (_, result, raw) = fx.post("/api/devices/batch/config/read", json!({
            "device_ids":[id],"reveal":true,"confirm":true
        })).await;
        assert_eq!(result["configs"][0]["ok"], true, "{raw}");
        assert_eq!(result["configs"][0]["redacted"], false);
        assert_eq!(result["configs"][0]["config"], cfg);
    }
    let cfg = concat!(
        r#"{"wps":"SYNTHETIC_WIFI_SECRET","uip":"192.168.1.1","WDF_SIGN_KEY1":"SYNTHETIC_SIGNATURE_SECRET"}"#,
        "\n~~--==~~--==\nwps=SYNTHETIC_TEMPLATE_WIFI WDF_SIGN_KEY1=SYNTHETIC_TEMPLATE_SIGN"
    );
    *fake.state.config.lock().unwrap() = cfg.into();
    let (_, result, raw) = fx.post("/api/devices/batch/config/read", json!({"device_ids":[id]})).await;
    assert_eq!(result["configs"][0]["ok"], true, "{raw}");
    for secret in ["SYNTHETIC_WIFI_SECRET","SYNTHETIC_SIGNATURE_SECRET","SYNTHETIC_TEMPLATE_WIFI","SYNTHETIC_TEMPLATE_SIGN"] {
        assert!(!raw.contains(secret), "{raw}");
    }
}

#[tokio::test]
async fn forward_readback_requires_exact_field_method_and_clear_not_wrong_scalar() {
    let mut fx = fixture().await;
    let base = json!({"wps":"fixture","uip":"192.168.1.1","method":8,
        "forwardUrl":"https://example.com/old","notifyUrl":"https://example.com/keep"});
    let fake = spawn_fake(&base.to_string()).await;
    let id = fx.add_device(&fake);
    let target = "https://example.com/new";
    let payload = json!({"device_ids":[id], "expected_instances":{
        (id.to_string()):fx.state.db.get_device(id).unwrap().unwrap().instance_id
    },"confirm":true,"forwardUrl":target,"notifyUrl":""});
    let wrong = [
        json!({"wps":"fixture","uip":"192.168.1.1","method":8,
            "forwardUrl":"https://example.com/old","notifyUrl":target}),
        json!({"wps":"fixture","uip":"192.168.1.1","method":8,
            "forwardUrl":target,"notifyUrl":""}),
        json!({"wps":"fixture","uip":"192.168.1.1","method":99,
            "forwardUrl":target,"notifyUrl":"https://example.com/keep"}),
        json!({"wps":"fixture","uip":"192.168.1.1","method":99,
            "forwardUrl":target}),
        json!({"wps":"fixture","uip":"192.168.1.1","method":99,
            "forwardUrl":target,"notifyUrl":null}),
    ];
    for after in wrong {
        *fake.state.config.lock().unwrap()=base.to_string();
        *fake.state.forward_persist_override.lock().unwrap()=Some(after.to_string());
        *fake.state.forward_response.lock().unwrap()=Some("{}".into());
        let (status, v, raw)=fx.post("/api/devices/batch/forward",payload.clone()).await;
        assert_eq!(status, StatusCode::OK, "{raw}");
        assert_eq!(v["results"][0]["status"], "unconfirmed", "{raw}");
        assert_eq!(v["success_count"], 0, "{raw}");
        assert!(v["results"][0].get("verified").is_none(), "{raw}");
    }
    // Even a positive acknowledgement cannot override a complete conflicting readback.
    *fake.state.config.lock().unwrap()=base.to_string();
    *fake.state.forward_persist_override.lock().unwrap()=Some(base.to_string());
    *fake.state.forward_response.lock().unwrap()=Some(r#"{"success":true}"#.into());
    let (_,v,raw)=fx.post("/api/devices/batch/forward",payload.clone()).await;
    assert_eq!(v["results"][0]["status"],"unconfirmed","{raw}");
    // Correct method and exact fields (including clearing notifyUrl) succeed.
    let correct=json!({"wps":"fixture","uip":"192.168.1.1","method":99,
        "forwardUrl":target,"notifyUrl":""});
    *fake.state.config.lock().unwrap()=base.to_string();
    *fake.state.forward_persist_override.lock().unwrap()=Some(correct.to_string());
    *fake.state.forward_response.lock().unwrap()=Some("{}".into());
    let (_,v,raw)=fx.post("/api/devices/batch/forward",payload.clone()).await;
    assert_eq!(v["results"][0]["verified"],"readback","{raw}");
    // A correct preexisting baseline alone does not prove an ambiguous response wrote it.
    *fake.state.forward_response.lock().unwrap()=Some("{}".into());
    let (_,v,raw)=fx.post("/api/devices/batch/forward",payload).await;
    assert_eq!(v["results"][0]["status"],"unconfirmed","{raw}");
}

#[tokio::test]
async fn ambiguous_config_backup_compare_and_restore_fail_closed() {
    use sha2::{Digest,Sha256};
    let valid=r#"{"wps":"fixture","uip":"192.168.1.1","name":"original"}"#;
    let invalid=r#"{"wps":"fixture","uip":"192.168.1.1","name":"other","name":"original"}"#;
    let mut fx = fixture().await;
    let fake = spawn_fake(invalid).await;
    let id = fx.add_device(&fake);
    let instance=fx.state.db.get_device(id).unwrap().unwrap().instance_id;
    let selection=json!({"device_id":id,"expected_instance_id":instance});
    let (s,_,raw)=fx.post("/api/config/backups/create",selection.clone()).await;
    assert_eq!(s,StatusCode::CONFLICT,"{raw}");
    *fake.state.config.lock().unwrap()=valid.into();
    let (s,created,raw)=fx.post("/api/config/backups/create",selection.clone()).await;
    assert_eq!(s,StatusCode::OK,"{raw}");
    let sid=created["snapshot_id"].as_i64().unwrap();
    // Simulate old version's correctly hashed but ambiguous snapshot.
    let hash=format!("{:x}",Sha256::digest(invalid.as_bytes()));
    fx.state.db.lock_conn().execute("UPDATE config_snapshots SET original_config=?1,original_hash=?2 WHERE id=?3",
        rusqlite::params![invalid,hash,sid]).unwrap();
    let (_,listed,raw)=fx.post("/api/config/backups/list",selection.clone()).await;
    assert_eq!(listed["items"][0]["restorable"], false, "{raw}");
    let args=json!({"device_id":id,"snapshot_id":sid,"expected_instance_id":instance,"confirm":true});
    for action in ["compare","restore"] {
        let (s,_,raw)=fx.post(&format!("/api/config/backups/{action}"),args.clone()).await;
        assert_eq!(s,StatusCode::CONFLICT,"{raw}");
    }
    assert_eq!(*fake.state.write_count.lock().unwrap(),0);
    assert_eq!(fake.config(),valid);
}

#[tokio::test]
async fn duplicate_readback_never_verified_or_blindly_rolled_back() {
    let original=r#"{"wps":"fixture","uip":"192.168.1.1","name":"original"}"#;
    let invalid=r#"{"wps":"fixture","uip":"192.168.1.1","name":"unintended","name":"target"}"#;
    let mut fx=fixture().await;
    let fake=spawn_fake(original).await;
    let id=fx.add_device(&fake);
    let mut body=json!({"device_ids":[id],"pattern":"original","replacement":"target","flags":""});
    let (_,preview,raw)=fx.post("/api/devices/batch/config/preview",body.clone()).await;
    assert_eq!(preview["previews"][0]["ok"],true,"{raw}");
    body["preview_id"]=preview["preview_id"].clone();
    // The device persisted an ambiguous config, not the requested one.
    *fake.state.next_write_config.lock().unwrap()=Some(invalid.into());
    let (s,result,raw)=fx.post("/api/devices/batch/config/write",body).await;
    assert_eq!(s,StatusCode::OK,"{raw}");
    assert_eq!(result["results"][0]["ok"],false,"{raw}");
    assert_eq!(result["results"][0]["rollback"],"conflict","{raw}");
    assert_eq!(*fake.state.write_count.lock().unwrap(),1,"do not blindly overwrite ambiguous config");
    assert_eq!(fake.config(),invalid);
}


#[tokio::test]
async fn forward_reply_from_different_physical_device_is_post_dispatch_unknown() {
    let mut fx=fixture().await;
    let fake=spawn_fake(SAMPLE_CONFIG).await;
    let id=fx.add_device(&fake);
    let instance=fx.state.db.get_device(id).unwrap().unwrap().instance_id;
    // This mock only supports the legacy Digest config interface. The
    // authenticated write response is the first physical identity evidence.
    *fake.state.forward_response.lock().unwrap()=Some(r#"{"success":true,"devId":"different-hardware"}"#.into());
    let (_,v,raw)=fx.post("/api/devices/batch/forward",json!({
        "device_ids":[id],"expected_instances":{(id.to_string()):instance},
        "confirm":true,"forwardUrl":"https://example.com/new","notifyUrl":""
    })).await;
    assert_eq!(v["results"][0]["status"],"unconfirmed","{raw}");
    assert_eq!(v["success_count"],0,"{raw}");
    assert!(fake.forward_form().iter().any(|(key,_)|key=="method"));
    assert_eq!(fx.state.db.get_device(id).unwrap().unwrap().last_seen_source,"identity_conflict");
}

#[tokio::test]
async fn config_write_reply_from_different_device_never_blindly_rolls_back() {
    let mut fx=fixture().await;
    let fake=spawn_fake(SAMPLE_CONFIG).await;
    let id=fx.add_device(&fake);
    let mut payload=json!({"device_ids":[id],"pattern":"dev1","replacement":"node1","flags":""});
    let (_,preview,raw)=fx.post("/api/devices/batch/config/preview",payload.clone()).await;
    assert_eq!(preview["previews"][0]["ok"],true,"{raw}");
    payload["preview_id"]=preview["preview_id"].clone();
    *fake.state.next_write_response.lock().unwrap()=Some(r#"{"success":true,"data":{"devId":"different-hardware"}}"#.into());
    let (_,v,raw)=fx.post("/api/devices/batch/config/write",payload).await;
    let row=&v["results"][0];
    assert_eq!(row["ok"],false,"{raw}");
    assert_eq!(row["changed"],true,"post-dispatch outcome is not known untouched: {raw}");
    assert_eq!(row["rollback"],"conflict","{raw}");
    assert_eq!(*fake.state.write_count.lock().unwrap(),1);
}
