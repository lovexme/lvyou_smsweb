//! v5.5.8 A路安全审计修复回归测试：
//! 1. config_preview 仅对已脱敏文本执行用户正则（重命名 wps/passwd/token 等键无法还原明文）+ 审计记录。
//! 2. url/webhook 类键打码 query 敏感参数与 userinfo（保留 URL 主体不整值替换 ***）。
//! 3. regex_shim 输出字节上限 MAX_OUTPUT_BYTES（线性/回溯/捕获展开均报错防 OOM）。
//! 4. regex_shim 单遍替换计数（replace_all_with_hits / count_matches）与预览->写入闭环。

use axum::body::Body;
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::ctrl::pct_decode;
use lvyou_smsweb_rust::devices::NewDevice;
use lvyou_smsweb_rust::regex_shim::{
    compile, count_matches, replace_all, replace_all_with_hits, EngineKind, RegexShimError,
    MAX_OUTPUT_BYTES,
};
use lvyou_smsweb_rust::{build_app, AppState};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-audit558a";

// ---------- 迷你假设备（参考 tests/stage2_config.rs） ----------

struct FakeState {
    config: Mutex<String>,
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
                    "Digest realm=\"asyncesp\", nonce=\"auditnonce558\", qop=\"auth\", algorithm=MD5",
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
            *st.config.lock().unwrap() = propf;
            (StatusCode::OK, Json(json!({"success": true}))).into_response()
        }
        _ => (StatusCode::NOT_FOUND, "unknown action").into_response(),
    }
}

async fn spawn_fake(config: &str) -> FakeDevice {
    let state = Arc::new(FakeState {
        config: Mutex::new(config.to_string()),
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
    let dir = std::env::temp_dir().join(format!("lvyou-audit558a-test-{}-{n}", std::process::id()));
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
                dev_id: format!("audit558-{}", self.next_mac),
                grp: "auto".into(),
                ip: "127.0.0.1".into(),
                port: fake.port as i64,
                mac: format!("aa:bb:cc:dd:ee:{:02x}", self.next_mac),
                user: "admin".into(),
                passwd: "mock-pass".into(),
                alias: "audit558".into(),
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

    async fn get(&self, uri: &str) -> (StatusCode, Value, String) {
        let (status, _, raw) = send(
            &self.app,
            req(Method::GET, uri, None, Some(&self.cookie), None),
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

// ---------- 测试用例 ----------

#[tokio::test]
async fn preview_cannot_bypass_redaction_by_renaming_secret_key() {
    let mut fx = fixture().await;
    let cfg = "{\"wps\":\"wifi-secret-999\",\"passwd\":\"admin-pass-888\",\"token\":\"tok-secret-777\",\"uip\":\"192.168.1.1\",\"name\":\"dev1\"}\n~~--==~~--==\ntpl";
    let fake = spawn_fake(cfg).await;
    let id = fx.add_device(&fake);

    // 攻击正则：把 wps/passwd/token 改名成普通键，企图让后置脱敏失效并在 replaced/diff 中读出明文。
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({
                "device_ids": [id],
                "pattern": "\"(wps|passwd|token)\"",
                "replacement": "\"plain_\\1\"",
                "flags": ""
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let p = &v["previews"][0];
    assert_eq!(p["ok"], json!(false), "{raw}");
    assert!(p["error"].as_str().unwrap_or("").contains("敏感"), "{raw}");
    for secret in ["wifi-secret-999", "admin-pass-888", "tok-secret-777"] {
        assert!(
            !raw.contains(secret),
            "预览响应（含 original/replaced/diff）不得泄漏明文 {secret}: {raw}"
        );
    }
    assert!(p.get("replaced").is_none(), "{raw}");

    // 补一条审计校验：config_preview 应落库审计记录。
    let (audit_status, audit_v, audit_raw) = fx.get("/api/audit?action=config_preview").await;
    assert_eq!(audit_status, StatusCode::OK, "{audit_raw}");
    assert!(
        audit_v["total"].as_i64().unwrap_or(0) >= 1,
        "应记录 config_preview 审计: {audit_raw}"
    );
}

#[tokio::test]
async fn config_read_redacts_url_and_webhook_query_secrets() {
    let mut fx = fixture().await;
    let cfg = "{\"wps\":\"wifi-secret-123\",\"uip\":\"192.168.1.1\",\"url\":\"http://x/cb?token=abc&ok=1\",\"webhook\":\"https://u:pass99@hook.example.com/cb?key=ksecret&bot_token=btok77&mode=fast&%74oken=SYNTHETIC_ENCODED_SECRET\"}";
    let fake = spawn_fake(cfg).await;
    let id = fx.add_device(&fake);

    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/config/read",
            json!({"device_ids": [id]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let item = &v["configs"][0];
    assert_eq!(item["ok"], json!(true), "{raw}");
    assert_eq!(item["redacted"], json!(true), "{raw}");
    for secret in ["abc", "pass99", "ksecret", "btok77", "wifi-secret-123", "SYNTHETIC_ENCODED_SECRET"] {
        assert!(
            !raw.contains(secret),
            "config/read 响应不应包含敏感值 {secret}: {raw}"
        );
    }
    let cfg_out = item["config"].as_str().unwrap();
    // url/webhook 应保留主体结构并只对敏感参数/凭据打码，而不是整值替换成 "***"。
    assert!(cfg_out.contains("http://x/cb?token=***&ok=1"), "{cfg_out}");
    assert!(
        cfg_out.contains("https://***@hook.example.com/cb?key=***&bot_token=***&mode=fast&%74oken=***"),
        "{cfg_out}"
    );
    // Encoded query keys are guarded exactly like plain query keys; no
    // raw regex hit can mutate/unwrap a hidden credential in the preview.
    let (_, preview, raw) = fx.post("/api/devices/batch/config/preview",json!({
        "device_ids":[id],"pattern":"SYNTHETIC_ENCODED_SECRET","replacement":"new","flags":""
    })).await;
    assert_eq!(preview["previews"][0]["ok"], false, "{raw}");
    assert!(!raw.contains("SYNTHETIC_ENCODED_SECRET"), "{raw}");
}

#[test]
fn regex_replace_output_limit_prevents_oom() {
    // 线性引擎：20,000 次匹配 × 1,000 字节替换 = 20MB > MAX_OUTPUT_BYTES (8MB)
    let linear = compile("a", "").unwrap();
    assert_eq!(linear.engine_kind(), EngineKind::Linear);
    let text = "a".repeat(20_000);
    let replacement = "x".repeat(1_000);
    let err = replace_all(&linear, &text, &replacement).unwrap_err();
    assert!(
        matches!(
            err,
            RegexShimError::OutputTooLong {
                limit: MAX_OUTPUT_BYTES,
                ..
            }
        ),
        "线性引擎超限应报错而非 OOM: {err}"
    );
    let err_hits = replace_all_with_hits(&linear, &text, &replacement).unwrap_err();
    assert!(
        matches!(
            err_hits,
            RegexShimError::OutputTooLong {
                limit: MAX_OUTPUT_BYTES,
                ..
            }
        ),
        "replace_all_with_hits 超限应报错: {err_hits}"
    );

    // 回溯引擎：前瞻强走 fancy-regex，同样受 MAX_OUTPUT_BYTES 上限保护
    let fancy = compile("a(?=a)", "").unwrap();
    assert_eq!(fancy.engine_kind(), EngineKind::Backtracking);
    let err_fancy = replace_all(&fancy, &text, &replacement).unwrap_err();
    assert!(
        matches!(
            err_fancy,
            RegexShimError::OutputTooLong {
                limit: MAX_OUTPUT_BYTES,
                ..
            }
        ),
        "回溯引擎超限应报错而非 OOM: {err_fancy}"
    );

    // 捕获组展开放大：单次匹配把 100KB 捕获组重复 200 次 = 20MB > 8MB
    let expand_re = compile("(.+)", "").unwrap();
    let big_line = "b".repeat(100_000);
    let bomb_rep = r"\1".repeat(200);
    let err_expand = replace_all(&expand_re, &big_line, &bomb_rep).unwrap_err();
    assert!(
        matches!(
            err_expand,
            RegexShimError::OutputTooLong {
                limit: MAX_OUTPUT_BYTES,
                ..
            }
        ),
        "捕获组展开超限应在分配前拦截: {err_expand}"
    );
}

#[tokio::test]
async fn regex_count_matches_and_preview_write_preserves_secrets() {
    let linear = compile(r"\d+", "").unwrap();
    assert_eq!(linear.engine_kind(), EngineKind::Linear);
    assert_eq!(count_matches(&linear, "a1 b22 c333").unwrap(), 3);
    assert_eq!(
        replace_all_with_hits(&linear, "a1 b22 c333", "N").unwrap(),
        ("aN bN cN".to_string(), 3)
    );

    let fancy = compile(r"(?<=x)\d+", "").unwrap();
    assert_eq!(fancy.engine_kind(), EngineKind::Backtracking);
    assert_eq!(fancy.count_matches("x1 y2 x33 x444").unwrap(), 3);
    assert_eq!(
        fancy.replace_all_with_hits("x1 y2 x33 x444", "N").unwrap(),
        ("xN y2 xN xN".to_string(), 3)
    );

    // 端到端：脱敏预览 + 原文写入不破坏设备端真实密钥
    let mut fx = fixture().await;
    let cfg = "{\"wps\":\"wifi-secret-keep\",\"uip\":\"192.168.1.1\",\"name\":\"dev1\"}\n~~--==~~--==\ntpl";
    let fake = spawn_fake(cfg).await;
    let id = fx.add_device(&fake);
    let pattern = "(?<=\"name\":\")dev(?=\\d)";

    let (status, pv, raw) = fx
        .post(
            "/api/devices/batch/config/preview",
            json!({"device_ids": [id], "pattern": pattern, "replacement": "node", "flags": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(pv["previews"][0]["hits"], json!(1), "{raw}");
    assert!(!raw.contains("wifi-secret-keep"), "{raw}");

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
    assert_eq!(wv["results"][0]["ok"], json!(true), "{wraw}");
    assert!(fake.config().contains("\"name\":\"node1\""));
    assert!(fake.config().contains("wifi-secret-keep"));
}
