//! fix2/b 回归测试：配置预览/写入语义分裂拦截 + 设备应答流式有界读。
//! 1. Transform::Regex 命中已打码敏感值（如 wps / 嵌套 Object/Array 标量敏感键 /
//!    URL 不可见 token 参数 / 数字敏感值 / 嵌套 auth.password）时，写前拒绝写入
//!    （ok=false, changed=false），不落快照、不下发设备。
//! 2. 仅命中普通字段、URL 可见域名/路径（token 不变）、或嵌套敏感对象 auth 内的
//!    非敏感字段（enabled）时正常写入成功（ok=true, changed=true），密钥原样保留。
//! 3. 设备返回超过 2MiB 应答时，有界流式读拦截并报「设备应答过大」。

use axum::body::Body;
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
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
const UI_PASS: &str = "Str0ng!pass-fix2b";
const SAMPLE_CONFIG: &str = "{\"wps\":\"wifi-secret-123\",\"uip\":\"192.168.1.1\",\"name\":\"dev1\",\"smtpPassword\":\"smtp-secret-456\",\"forwardUrl\":\"https://example.com/hook?token=abc123\"}\n~~--==~~--==\nold-template";

// ---------- 迷你假设备（参考 tests/audit_558_a.rs & tests/stage2_config.rs） ----------

struct FakeState {
    config: Mutex<String>,
    write_count: Mutex<u32>,
    last_write_propf: Mutex<Option<String>>,
    oversized_response: Mutex<bool>,
    oversized_preflight_response: Mutex<bool>,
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
                    "Digest realm=\"asyncesp\", nonce=\"fix2bnonce\", qop=\"auth\", algorithm=MD5",
                )],
                "auth required",
            )
                .into_response(),
        )
    }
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
    if (*st.oversized_response.lock().unwrap() && q.get("a").map(String::as_str)==Some("getHtmlData_propfMgr"))
        || (*st.oversized_preflight_response.lock().unwrap() && q.get("a").map(String::as_str)==Some("getHtmlData_passwdMgr")) {
        return (StatusCode::OK, "x".repeat(2 * 1024 * 1024 + 1024)).into_response();
    }
    match q.get("a").map(|s| s.as_str()) {
        Some("getHtmlData_propfMgr") => {
            let cfg = st.config.lock().unwrap().clone();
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
            *st.write_count.lock().unwrap() += 1;
            *st.last_write_propf.lock().unwrap() = Some(propf.clone());
            *st.config.lock().unwrap() = propf;
            (StatusCode::OK, Json(json!({"success": true}))).into_response()
        }
        _ => (StatusCode::NOT_FOUND, "unknown action").into_response(),
    }
}

async fn spawn_fake(config: &str) -> FakeDevice {
    let state = Arc::new(FakeState {
        config: Mutex::new(config.to_string()),
        write_count: Mutex::new(0),
        last_write_propf: Mutex::new(None),
        oversized_response: Mutex::new(false),
        oversized_preflight_response: Mutex::new(false),
    });
    let app = Router::new()
        .route("/mgr", post(fake_mgr_post))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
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

    fn write_count(&self) -> u32 {
        *self.state.write_count.lock().unwrap()
    }

    fn last_write_propf(&self) -> Option<String> {
        self.state.last_write_propf.lock().unwrap().clone()
    }
}

// ---------- Fixture ----------

struct Fixture {
    app: Router,
    state: Arc<AppState>,
    cookie: String,
    csrf: String,
    next_mac: u8,
}

async fn fixture() -> Fixture {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-fix2b-test-{}-{n}", std::process::id()));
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
        next_mac: 1,
    }
}

impl Fixture {
    fn add_device(&mut self, fake: &FakeDevice) -> i64 {
        self.next_mac += 1;
        self.state
            .db
            .insert_device(&NewDevice {
                dev_id: format!("fix2b-{}", self.next_mac),
                grp: "auto".into(),
                ip: "127.0.0.1".into(),
                port: fake.port as i64,
                mac: format!("aa:bb:cc:dd:ee:{:02x}", self.next_mac),
                user: "admin".into(),
                passwd: "mock-pass".into(),
                alias: "fix2b".into(),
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

    fn snapshot_count(&self, device_id: i64) -> i64 {
        let conn = self.state.db.0.lock().unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM config_snapshots WHERE device_id=?1",
            [device_id],
            |r| r.get(0),
        )
        .unwrap_or(0)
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

// ---------- 测试用例 ----------

#[tokio::test]
async fn regex_write_blocks_when_hitting_redacted_secret_value() {
    let mut fx = fixture().await;
    let fake = spawn_fake(SAMPLE_CONFIG).await;
    let id = fx.add_device(&fake);

    // 正则把 "1" 替换为 "9"：预览中只看到普通字段变更（wps/token 已被打码成 ***），
    // 若放行写入则会静默篡改设备真实 wps（wifi-secret-123 -> wifi-secret-923）。
    let (status, pv, praw) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({
                "device_ids": [id],
                "pattern": "1",
                "replacement": "9",
                "flags": ""
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{praw}");
    assert_eq!(pv["previews"][0]["ok"], json!(false), "{praw}");
    assert!(pv["previews"][0]["error"].as_str().unwrap_or("").contains("敏感"), "{praw}");
    assert!(!praw.contains("wifi-secret-123"), "预览不应泄漏密钥: {praw}");

    let preview_id = pv["preview_id"].as_str().unwrap().to_string();
    let (status, wv, wraw) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({
                "device_ids": [id],
                "pattern": "1",
                "replacement": "9",
                "flags": "",
                "preview_id": preview_id
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{wraw}");
    let r = &wv["results"][0];
    assert_eq!(r["ok"], json!(false), "命中敏感值必须拦截: {wraw}");
    assert_eq!(r["changed"], json!(false), "拦截后 changed 应为 false: {wraw}");
    assert!(
        r["error"].as_str().unwrap_or("").contains("敏感"),
        "错误文案应说明命中敏感配置: {wraw}"
    );
    assert!(
        r.get("snapshot_id").is_none(),
        "拦截后不得落快照: {wraw}"
    );
    assert_eq!(fake.write_count(), 0, "拦截后不得向设备下发 updateProf");
    assert!(fake.last_write_propf().is_none(), "设备不应收到写入请求体");
    assert_eq!(
        fake.config(),
        SAMPLE_CONFIG,
        "设备配置（含 wps 原值）必须保持未被篡改"
    );
    assert_eq!(fx.snapshot_count(id), 0, "拦截后不应落 config_snapshots 记录");
}

#[tokio::test]
async fn regex_write_blocks_nested_numeric_secret_and_url_key() {
    let mut fx = fixture().await;

    // 场景 1：嵌套 Object / Array 中的敏感键（含数字类型敏感值）被正则命中
    let nested_cfg = "{\"wps\":\"wifi-keep\",\"uip\":\"192.168.0.2\",\"name\":\"node1\",\"nested\":{\"api_key\":12345},\"items\":[{\"token\":\"tok-1\"}]}\n~~--==~~--==\ntpl";
    let fake_nested = spawn_fake(nested_cfg).await;
    let id_nested = fx.add_device(&fake_nested);

    let (status, pv, praw) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({"device_ids": [id_nested], "pattern": "1", "replacement": "9", "flags": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{praw}");
    let preview_id = pv["preview_id"].as_str().unwrap().to_string();

    let (status, wv, wraw) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({
                "device_ids": [id_nested],
                "pattern": "1",
                "replacement": "9",
                "flags": "",
                "preview_id": preview_id
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{wraw}");
    assert_eq!(wv["results"][0]["ok"], json!(false), "{wraw}");
    assert_eq!(wv["results"][0]["changed"], json!(false), "{wraw}");
    assert_eq!(fake_nested.write_count(), 0);
    assert_eq!(fake_nested.config(), nested_cfg);
    assert_eq!(fx.snapshot_count(id_nested), 0);

    // 场景 2：is_config_url_key（forwardUrl）仅修改可见域名（alpha->beta，token 不变）应放行
    // 独立 fixture：devices.ip 有 UNIQUE 约束，同一库里多台 127.0.0.1 设备插不进去
    let mut fx = fixture().await;
    let url_cfg = "{\"wps\":\"wifi-keep\",\"uip\":\"192.168.0.2\",\"name\":\"dev-alpha\",\"forwardUrl\":\"https://alpha.example.com/hook?token=tok\"}\n~~--==~~--==\ntpl";
    let fake_url = spawn_fake(url_cfg).await;
    let id_url = fx.add_device(&fake_url);

    let (status, pv, praw) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({"device_ids": [id_url], "pattern": "alpha", "replacement": "beta", "flags": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{praw}");
    assert_eq!(pv["previews"][0]["ok"], json!(true), "{praw}");
    assert_eq!(pv["previews"][0]["changed"], json!(true), "{praw}");
    assert!(!praw.contains("token=tok"), "预览不应泄漏 URL token: {praw}");
    let preview_id = pv["preview_id"].as_str().unwrap().to_string();

    let (status, wv, wraw) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({
                "device_ids": [id_url],
                "pattern": "alpha",
                "replacement": "beta",
                "flags": "",
                "preview_id": preview_id
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{wraw}");
    let r = &wv["results"][0];
    assert_eq!(r["ok"], json!(true), "改 forwardUrl 可见域名应放行: {wraw}");
    assert_eq!(r["changed"], json!(true), "{wraw}");
    assert!(r["snapshot_id"].as_i64().unwrap_or(0) > 0, "{wraw}");
    assert_eq!(fake_url.write_count(), 1);
    let final_cfg = fake_url.config();
    assert!(
        final_cfg.contains("\"forwardUrl\":\"https://beta.example.com/hook?token=tok\""),
        "应更新可见域名并保留原 token: {final_cfg}"
    );
    assert!(final_cfg.contains("\"name\":\"dev-beta\""), "{final_cfg}");
    assert!(final_cfg.contains("\"wps\":\"wifi-keep\""), "{final_cfg}");
    assert_eq!(fx.snapshot_count(id_url), 1);
}

#[tokio::test]
async fn regex_write_blocks_when_hitting_url_secret_token() {
    let mut fx = fixture().await;
    // name 含 "abc" 触发预览变更，forwardUrl 的 token=abc123 在预览中被打码成 ***；
    // wps 不含 "abc"，确保拦截完全由 URL 不可见 token 变更触发。
    let url_cfg = "{\"wps\":\"wifi-keep\",\"uip\":\"192.168.0.2\",\"name\":\"dev-abc\",\"forwardUrl\":\"https://example.com/hook?token=abc123\"}\n~~--==~~--==\ntpl";
    let fake_url = spawn_fake(url_cfg).await;
    let id_url = fx.add_device(&fake_url);

    let (status, pv, praw) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({"device_ids": [id_url], "pattern": "abc", "replacement": "xyz", "flags": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{praw}");
    assert_eq!(pv["previews"][0]["ok"], json!(false), "{praw}");
    assert!(pv["previews"][0]["error"].as_str().unwrap_or("").contains("敏感"), "{praw}");
    assert!(!praw.contains("abc123"), "预览不应泄漏 URL token: {praw}");
    let preview_id = pv["preview_id"].as_str().unwrap().to_string();

    let (status, wv, wraw) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({
                "device_ids": [id_url],
                "pattern": "abc",
                "replacement": "xyz",
                "flags": "",
                "preview_id": preview_id
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{wraw}");
    let r = &wv["results"][0];
    assert_eq!(r["ok"], json!(false), "改 URL 不可见 token 值必须拦截: {wraw}");
    assert_eq!(r["changed"], json!(false), "{wraw}");
    assert!(
        r["error"].as_str().unwrap_or("").contains("敏感"),
        "错误文案应说明命中敏感配置: {wraw}"
    );
    assert!(r.get("snapshot_id").is_none(), "拦截后不得落快照: {wraw}");
    assert_eq!(fake_url.write_count(), 0);
    assert!(fake_url.last_write_propf().is_none());
    assert_eq!(fake_url.config(), url_cfg);
    assert_eq!(fx.snapshot_count(id_url), 0);
}

#[tokio::test]
async fn regex_write_nested_secret_object_allows_non_secret_and_blocks_password() {
    let auth_cfg = "{\"wps\":\"wifi-keep\",\"uip\":\"192.168.0.2\",\"name\":\"dev-pw\",\"auth\":{\"enabled\":true,\"password\":\"pw123\"}}\n~~--==~~--==\ntpl";

    // 方向 1：嵌套敏感对象 auth 内只改非敏感字段 enabled（true->false）应放行
    let mut fx = fixture().await;
    let fake_allow = spawn_fake(auth_cfg).await;
    let id_allow = fx.add_device(&fake_allow);

    let (status, pv, praw) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({"device_ids": [id_allow], "pattern": "true", "replacement": "false", "flags": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{praw}");
    assert_eq!(pv["previews"][0]["ok"], json!(true), "{praw}");
    assert_eq!(pv["previews"][0]["changed"], json!(true), "{praw}");
    assert!(!praw.contains("pw123"), "预览不应泄漏 auth.password: {praw}");
    let preview_id = pv["preview_id"].as_str().unwrap().to_string();

    let (status, wv, wraw) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({
                "device_ids": [id_allow],
                "pattern": "true",
                "replacement": "false",
                "flags": "",
                "preview_id": preview_id
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{wraw}");
    let r = &wv["results"][0];
    assert_eq!(r["ok"], json!(true), "仅改 auth.enabled 应放行: {wraw}");
    assert_eq!(r["changed"], json!(true), "{wraw}");
    assert!(r["snapshot_id"].as_i64().unwrap_or(0) > 0, "{wraw}");
    assert_eq!(fake_allow.write_count(), 1);
    let final_cfg = fake_allow.config();
    assert!(final_cfg.contains("\"enabled\":false"), "{final_cfg}");
    assert!(final_cfg.contains("\"password\":\"pw123\""), "{final_cfg}");
    assert!(final_cfg.contains("\"wps\":\"wifi-keep\""), "{final_cfg}");
    assert_eq!(fx.snapshot_count(id_allow), 1);

    // 方向 2：嵌套敏感对象 auth 内命中 password（pw->xx）应拦截
    // 独立 fixture：devices.ip 有 UNIQUE 约束
    let mut fx = fixture().await;
    let fake_block = spawn_fake(auth_cfg).await;
    let id_block = fx.add_device(&fake_block);

    let (status, pv, praw) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({"device_ids": [id_block], "pattern": "pw", "replacement": "xx", "flags": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{praw}");
    assert_eq!(pv["previews"][0]["ok"], json!(false), "{praw}");
    assert!(pv["previews"][0]["error"].as_str().unwrap_or("").contains("敏感"), "{praw}");
    assert!(!praw.contains("pw123"), "预览不应泄漏 auth.password: {praw}");
    let preview_id = pv["preview_id"].as_str().unwrap().to_string();

    let (status, wv, wraw) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({
                "device_ids": [id_block],
                "pattern": "pw",
                "replacement": "xx",
                "flags": "",
                "preview_id": preview_id
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{wraw}");
    let r = &wv["results"][0];
    assert_eq!(r["ok"], json!(false), "改 auth.password 必须拦截: {wraw}");
    assert_eq!(r["changed"], json!(false), "{wraw}");
    assert!(
        r["error"].as_str().unwrap_or("").contains("敏感"),
        "错误文案应说明命中敏感配置: {wraw}"
    );
    assert!(r.get("snapshot_id").is_none(), "拦截后不得落快照: {wraw}");
    assert_eq!(fake_block.write_count(), 0);
    assert!(fake_block.last_write_propf().is_none());
    assert_eq!(fake_block.config(), auth_cfg);
    assert_eq!(fx.snapshot_count(id_block), 0);
}

#[tokio::test]
async fn regex_write_allows_normal_non_secret_field_change() {
    let mut fx = fixture().await;
    let fake = spawn_fake(SAMPLE_CONFIG).await;
    let id = fx.add_device(&fake);

    // 仅命中普通字段 name（不触碰 wps / smtpPassword / forwardUrl），应正常写入成功
    let pattern = "(?<=\"name\":\")dev(?=\\d)";
    let (status, pv, praw) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({
                "device_ids": [id],
                "pattern": pattern,
                "replacement": "node",
                "flags": ""
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{praw}");
    assert_eq!(pv["previews"][0]["ok"], json!(true), "{praw}");
    assert_eq!(pv["previews"][0]["changed"], json!(true), "{praw}");

    let preview_id = pv["preview_id"].as_str().unwrap().to_string();
    let (status, wv, wraw) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({
                "device_ids": [id],
                "pattern": pattern,
                "replacement": "node",
                "flags": "",
                "preview_id": preview_id
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{wraw}");
    let r = &wv["results"][0];
    assert_eq!(r["ok"], json!(true), "普通字段正则不应误杀: {wraw}");
    assert_eq!(r["changed"], json!(true), "{wraw}");
    assert!(r["snapshot_id"].as_i64().unwrap_or(0) > 0, "{wraw}");
    assert_eq!(fake.write_count(), 1);
    let final_cfg = fake.config();
    assert!(final_cfg.contains("\"name\":\"node1\""), "{final_cfg}");
    assert!(final_cfg.contains("\"wps\":\"wifi-secret-123\""), "{final_cfg}");
    assert!(
        final_cfg.contains("\"smtpPassword\":\"smtp-secret-456\""),
        "{final_cfg}"
    );
    assert!(
        final_cfg.contains("\"forwardUrl\":\"https://example.com/hook?token=abc123\""),
        "{final_cfg}"
    );
}

#[tokio::test]
async fn oversized_device_response_is_rejected() {
    let mut fx = fixture().await;
    let fake = spawn_fake(SAMPLE_CONFIG).await;
    *fake.state.oversized_response.lock().unwrap() = true;
    let id = fx.add_device(&fake);

    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/config/read",
            json!({"device_ids": [id]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["configs"][0]["ok"], json!(false), "{raw}");
    assert_eq!(v["configs"][0]["error"], json!("设备应答过大"), "{raw}");
}

#[tokio::test]
async fn oversized_identity_preflight_blocks_config_and_write() {
    let mut fx = fixture().await;
    let fake = spawn_fake(SAMPLE_CONFIG).await;
    *fake.state.oversized_preflight_response.lock().unwrap() = true;
    let id=fx.add_device(&fake);
    let (_,v,raw)=fx.post("/api/devices/batch/config/read",json!({"device_ids":[id]})).await;
    assert_eq!(v["configs"][0]["ok"], false,"{raw}");
    assert_eq!(v["configs"][0]["error"], "设备返回格式异常，无法确认结果","{raw}");
    assert!(v["configs"][0].get("config").is_none(),"{raw}");
    let (_,v,raw)=fx.post("/api/devices/batch/config/preview",json!({
        "device_ids":[id],"pattern":"dev1","replacement":"node","flags":""
    })).await;
    assert_eq!(v["previews"][0]["ok"], false,"{raw}");
    assert_eq!(fake.write_count(),0);
    assert_eq!(fx.snapshot_count(id),0);
}

#[tokio::test]
async fn regex_write_blocks_when_hitting_redacted_plain_string_fragments() {
    // 交叉验证阻断 2：redact_json_value 对 JSON 内所有 Value::String 都会跑
    // redact_sensitive_text，非敏感键（headers/note）与数组元素里的 Bearer/token=
    // 在预览中已被打码；写前校验必须同样按「打码片段是否变化」拦截。
    // pattern 同时命中可见字段 name（dev-abc）与被打码的 Bearer 片段（abc123），
    // 这样预览 changed=true、会真的进入写路径；若不拦截，headers/notes 会被静默改掉。
    let cfg = "{\"wps\":\"wifi-keep\",\"uip\":\"192.168.0.2\",\"name\":\"dev-abc\",\"headers\":\"Authorization: Bearer abc123\",\"notes\":[\"Bearer abc123\"]}\n~~--==~~--==\ntpl";

    // 方向 1：正则命中 headers/notes 里的 Bearer 片段 → 拦截
    let mut fx = fixture().await;
    let fake_block = spawn_fake(cfg).await;
    let id_block = fx.add_device(&fake_block);
    let (status, pv, praw) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({"device_ids": [id_block], "pattern": "abc", "replacement": "xyz", "flags": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{praw}");
    assert_eq!(pv["previews"][0]["ok"], json!(false), "{praw}");
    assert!(pv["previews"][0]["error"].as_str().unwrap_or("").contains("敏感"), "{praw}");
    assert!(!praw.contains("abc123"), "预览不应泄漏 Bearer 片段: {praw}");
    let preview_id = pv["preview_id"].as_str().unwrap().to_string();
    let (status, wv, wraw) = fx
        .post(
            "/api/devices/batch/config/write",
            json!({
                "device_ids": [id_block],
                "pattern": "abc",
                "replacement": "xyz",
                "flags": "",
                "preview_id": preview_id
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{wraw}");
    let r = &wv["results"][0];
    assert_eq!(r["ok"], json!(false), "命中被打码的普通字符串片段必须拦截: {wraw}");
    assert_eq!(r["changed"], json!(false), "{wraw}");
    assert!(
        r["error"].as_str().unwrap_or("").contains("敏感"),
        "错误文案应说明命中敏感配置: {wraw}"
    );
    assert!(r.get("snapshot_id").is_none(), "{wraw}");
    assert_eq!(fake_block.write_count(), 0);
    assert_eq!(fake_block.config(), cfg);
    assert_eq!(fx.snapshot_count(id_block), 0);

    // 方向 2：正则只改可见的 name 字段（不触碰任何被打码片段）→ 放行
    let mut fx2 = fixture().await;
    let fake_allow = spawn_fake(cfg).await;
    let id_allow = fx2.add_device(&fake_allow);
    let (status, pv, praw) = fx2
        .post(
            "/api/devices/batch/config/preview",
            json!({"device_ids": [id_allow], "pattern": "dev-abc", "replacement": "dev-xyz", "flags": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{praw}");
    let preview_id = pv["preview_id"].as_str().unwrap().to_string();
    let (status, wv, wraw) = fx2
        .post(
            "/api/devices/batch/config/write",
            json!({
                "device_ids": [id_allow],
                "pattern": "dev-abc",
                "replacement": "dev-xyz",
                "flags": "",
                "preview_id": preview_id
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{wraw}");
    let r = &wv["results"][0];
    assert_eq!(r["ok"], json!(true), "仅改可见 name 应放行: {wraw}");
    assert_eq!(r["changed"], json!(true), "{wraw}");
    assert_eq!(fake_allow.write_count(), 1);
    let final_cfg = fake_allow.config();
    assert!(final_cfg.contains("Bearer abc123"), "{final_cfg}");
    assert!(final_cfg.contains("dev-xyz"), "{final_cfg}");
    assert_eq!(fx2.snapshot_count(id_allow), 1);
}
