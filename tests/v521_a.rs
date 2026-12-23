//! v5.2.1 A 路回归（身份/预览/扫描/配置并发）：
//! - P0-1 配置预览绑身份：同 id 替换设备 409 零写入（含 !changed）、
//!   正常一次、并发消费单胜者；
//! - P0-2 扫描 ip 匹配无佐证 fail-closed：instance 轮换、身份
//!   未确认、不继承 alias/group/devId/mac，旧预览失效；有 devId
//!   佐证不变；
//! - P1-1 增强转发强制 preview_id、普通转发/批量删除强制
//!   confirm:true，无门 400 设备零请求；
//! - P1-2 排队期间设备被替换不写入（锁内复核）；
//! - P1-3 转发回读字段精确值+基线差异（子串/已是目标值不假确认，
//!   method=0 unconfirmed）；
//! - P1-5 回滚冲突不覆盖并发新写入；正常回滚仍成功；
//! - P1-7 devices AUTOINCREMENT 迁移（旧库两次打开、历史 id
//!   不复用）；P1-8 批量删除全缺失顶层 ok:false。
//! 全部假设备，未真机验证。

use axum::body::Body;
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{header, HeaderMap, Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::ctrl::pct_decode;
use lvyou_smsweb_rust::db::Db;
use lvyou_smsweb_rust::devices::NewDevice;
use lvyou_smsweb_rust::{build_app, AppState};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-v521a";
const SAMPLE: &str = "{\"wps\":\"wifi-secret-123\",\"uip\":\"192.168.1.1\",\"name\":\"dev1\",\"method\":8,\"forwardUrl\":\"https://old.example.com/hook\",\"notifyUrl\":\"https://old.example.com/notify\"}\n~~--==~~--==\nold-template";

// ---------- 假设备 ----------

#[derive(Default)]
struct FakeState {
    config: Mutex<String>,
    hits: Mutex<u32>,
    write_count: Mutex<u32>,
    forward_count: Mutex<u32>,
    forward_resp: Mutex<(u16, String)>,
    forward_persist: Mutex<bool>,
    dev_id: Mutex<Option<String>>,
    mutate_after_write: Mutex<Option<String>>,
    corrupt_after_write: Mutex<bool>,
    corrupt_next_read: Mutex<bool>,
    update_delay_ms: Mutex<u64>,
}

#[derive(Clone)]
struct Fake {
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

fn guard(st: &FakeState, headers: &HeaderMap) -> Option<Response> {
    *st.hits.lock().unwrap() += 1;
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

async fn fake_mgr_get(State(st): State<Arc<FakeState>>, headers: HeaderMap) -> Response {
    if let Some(r) = guard(&st, &headers) {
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
    if let Some(r) = guard(&st, &headers) {
        return r;
    }
    match q.get("a").map(|s| s.as_str()) {
        Some("getHtmlData_passwdMgr") => (
            StatusCode::OK,
            Json(json!({"success": true, "data": {"TOKEN": "faketoken123"}})),
        )
            .into_response(),
        Some("getHtmlData_propfMgr") => {
            let mut cfg = st.config.lock().unwrap().clone();
            {
                let mut c = st.corrupt_next_read.lock().unwrap();
                if *c {
                    *c = false;
                    cfg.push_str("\nCORRUPTED");
                }
            }
            (
                StatusCode::OK,
                Json(json!({"success": true, "data": {"PROPF": cfg}})),
            )
                .into_response()
        }
        Some("updateProf") => {
            let delay = *st.update_delay_ms.lock().unwrap();
            if delay > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            }
            let form = parse_form(&body);
            let propf = form
                .iter()
                .find(|(k, _)| k == "propf")
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            *st.write_count.lock().unwrap() += 1;
            let stored = match st.mutate_after_write.lock().unwrap().take() {
                Some(third) => third,
                None => propf,
            };
            *st.config.lock().unwrap() = stored;
            {
                let mut arm = st.corrupt_after_write.lock().unwrap();
                if *arm {
                    *arm = false;
                    *st.corrupt_next_read.lock().unwrap() = true;
                }
            }
            (StatusCode::OK, Json(json!({"success": true}))).into_response()
        }
        _ => (StatusCode::NOT_FOUND, "unknown").into_response(),
    }
}

async fn fake_ctrl(
    State(st): State<Arc<FakeState>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    *st.hits.lock().unwrap() += 1;
    let mut v = json!({"type": 402, "code": 0, "val": {}});
    if let Some(d) = st.dev_id.lock().unwrap().clone() {
        v["devId"] = json!(d);
    }
    let _ = q;
    (StatusCode::OK, Json(v)).into_response()
}

async fn fake_forward(
    State(st): State<Arc<FakeState>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if let Some(r) = guard(&st, &headers) {
        return r;
    }
    *st.forward_count.lock().unwrap() += 1;
    if *st.forward_persist.lock().unwrap() {
        // 模拟设备把 forwardUrl/notifyUrl 落入 PROPF 主 JSON
        let form = parse_form(&body);
        let cfg = st.config.lock().unwrap().clone();
        let (main, tail) = match cfg.split_once("~~--==~~--==") {
            Some((m, t)) => (m.trim().to_string(), format!("\n~~--==~~--=={t}")),
            None => (cfg.trim().to_string(), String::new()),
        };
        if let Ok(Value::Object(mut m)) = serde_json::from_str::<Value>(&main) {
            for (k, v) in &form {
                m.insert(k.clone(), json!(v));
            }
            *st.config.lock().unwrap() = format!("{}{tail}", Value::Object(m));
        }
    }
    let (status, text) = st.forward_resp.lock().unwrap().clone();
    let status = if status == 0 { 200 } else { status };
    (StatusCode::from_u16(status).unwrap(), text).into_response()
}

async fn spawn_fake(config: &str) -> Fake {
    let state = Arc::new(FakeState {
        config: Mutex::new(config.to_string()),
        forward_resp: Mutex::new((200, "{}".to_string())),
        ..Default::default()
    });
    let app = Router::new()
        .route("/mgr", get(fake_mgr_get).post(fake_mgr_post))
        .route("/ctrl", get(fake_ctrl))
        .route("/saveForwardConfig", post(fake_forward))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Fake { state, port }
}

impl Fake {
    fn config(&self) -> String {
        self.state.config.lock().unwrap().clone()
    }
    fn hits(&self) -> u32 {
        *self.state.hits.lock().unwrap()
    }
    fn writes(&self) -> u32 {
        *self.state.write_count.lock().unwrap()
    }
}

// ---------- Fixture ----------

struct Fixture {
    app: Router,
    state: Arc<AppState>,
    cookie: String,
    csrf: String,
}

async fn fixture() -> Fixture {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-v521a-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut map = HashMap::new();
    map.insert(
        "BMDB".into(),
        dir.join("data.db").to_string_lossy().to_string(),
    );
    map.insert(
        "BMSTATIC".into(),
        dir.join("static").to_string_lossy().to_string(),
    );
    map.insert("BMUIPASS".into(), UI_PASS.into());
    map.insert("BMDEVALLOWLOOPBACK".into(), "1".into());
    map.insert("BMCTRLTIMEOUTMS".into(), "3000".into());
    let state = AppState::new(Config::from_map(&map).expect("config")).expect("state");
    let app = build_app(state.clone());
    let (status, headers, resp) = send(
        &app,
        req(
            Method::POST,
            "/api/login",
            Some(json!({"username": "admin", "password": UI_PASS}).to_string()),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "login {resp}");
    let cookie = cookie_pair(&headers, "board_mgr_auth").unwrap();
    let csrf = cookie_pair(&headers, "board_mgr_csrf")
        .unwrap()
        .split('=')
        .nth(1)
        .unwrap()
        .to_string();
    Fixture {
        app,
        state,
        cookie,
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
    let mut b = Request::builder().method(method).uri(uri);
    if body.is_some() {
        b = b.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    let mut r = b.body(Body::from(body.unwrap_or_default())).unwrap();
    r.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:12345".parse::<SocketAddr>().unwrap(),
    ));
    r
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, String) {
    let resp = app.clone().oneshot(request).await.expect("oneshot");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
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

impl Fixture {
    async fn post(&self, uri: &str, body: Value) -> (StatusCode, Value, String) {
        let (s, _, raw) = send(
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
        (s, serde_json::from_str(&raw).unwrap_or(Value::Null), raw)
    }
    async fn get(&self, uri: &str) -> (StatusCode, Value, String) {
        let (s, _, raw) = send(
            &self.app,
            req(Method::GET, uri, None, Some(&self.cookie), None),
        )
        .await;
        (s, serde_json::from_str(&raw).unwrap_or(Value::Null), raw)
    }
    async fn delete(&self, uri: &str) -> (StatusCode, Value, String) {
        let (s, _, raw) = send(
            &self.app,
            req(
                Method::DELETE,
                uri,
                None,
                Some(&self.cookie),
                Some(&self.csrf),
            ),
        )
        .await;
        (s, serde_json::from_str(&raw).unwrap_or(Value::Null), raw)
    }
    fn add_device(&self, fake: &Fake, ip: &str, dev_id: &str, mac: &str) -> i64 {
        self.state
            .db
            .insert_device(&NewDevice {
                dev_id: dev_id.into(),
                grp: "auto".into(),
                ip: ip.into(),
                port: fake.port as i64,
                mac: mac.into(),
                user: "admin".into(),
                passwd: "mock-pass".into(),
                alias: "fake".into(),
            })
            .expect("insert")
    }
    /// 以指定 id 直插（模拟 id 复用的替换设备）
    fn insert_explicit(&self, id: i64, fake: &Fake, ip: &str, dev_id: &str, mac: &str) {
        let conn = self.state.db.0.lock().unwrap();
        conn.execute(
            "INSERT INTO devices(id,devId,grp,ip,port,mac,user,passwd,alias,instance_id) \
             VALUES(?1,?2,'auto',?3,?4,?5,'admin','mock-pass','squatter',?6)",
            rusqlite::params![
                id,
                dev_id,
                ip,
                fake.port as i64,
                mac,
                lvyou_smsweb_rust::db::new_instance_id()
            ],
        )
        .unwrap();
    }
    fn sql_i64(&self, sql: &str, id: i64) -> i64 {
        let conn = self.state.db.0.lock().unwrap();
        conn.query_row(sql, [id], |r| r.get(0)).unwrap()
    }
    async fn preview(&self, ids: &[i64], pattern: &str, replacement: &str) -> (String, Value) {
        let (s, v, raw) = self
            .post(
                "/api/devices/batch/config/preview",
                json!({"device_ids": ids, "pattern": pattern, "replacement": replacement, "flags": ""}),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "preview {raw}");
        (v["preview_id"].as_str().unwrap().to_string(), v)
    }
    async fn write(
        &self,
        ids: &[i64],
        pattern: &str,
        replacement: &str,
        preview_id: &str,
    ) -> (StatusCode, Value, String) {
        self.post(
            "/api/devices/batch/config/write",
            json!({"device_ids": ids, "pattern": pattern, "replacement": replacement,
                   "flags": "", "preview_id": preview_id}),
        )
        .await
    }
    async fn scan_and_wait(&self, payload: Value) -> Value {
        let (s, v, raw) = self.post("/api/scan/start", payload).await;
        assert_eq!(s, StatusCode::OK, "scan start {raw}");
        let scan_id = v["scanId"].as_str().unwrap().to_string();
        for _ in 0..200 {
            let (s, v, raw) = self.get(&format!("/api/scan/status/{scan_id}")).await;
            assert_eq!(s, StatusCode::OK, "scan status {raw}");
            if !matches!(v["status"].as_str(), Some("running" | "saving")) {
                return v;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("scan timeout");
    }
}

// ---------- P0-1 ----------

#[tokio::test]
async fn p0_1_replaced_same_id_409_zero_write() {
    let fx = fixture().await;
    let fake_a = spawn_fake(SAMPLE).await;
    let id = fx.add_device(&fake_a, "127.0.0.1", "devA", "aa:aa:aa:aa:aa:01");
    let pattern = "\"name\":\"dev1\"";
    let replacement = "\"name\":\"node1\"";
    let (preview_id, v) = fx.preview(&[id], pattern, replacement).await;
    assert_eq!(v["previews"][0]["changed"], json!(true), "{v}");

    // 删 A，同 id 登记 B（同默认配置、不同硬件身份）
    let instance = fx.state.db.get_device(id).unwrap().unwrap().instance_id;
    let (s, _, raw) = fx
        .delete(&format!(
            "/api/devices/{id}?expected_instance_id={instance}"
        ))
        .await;
    assert_eq!(s, StatusCode::OK, "{raw}");
    let fake_b = spawn_fake(SAMPLE).await;
    fx.insert_explicit(id, &fake_b, "127.0.0.1", "devB", "bb:bb:bb:bb:bb:02");

    let (s, v, raw) = fx.write(&[id], pattern, replacement, &preview_id).await;
    assert_eq!(s, StatusCode::CONFLICT, "旧预览写替换设备须 409: {raw}");
    assert_eq!(fake_b.writes(), 0, "B 零写入");
    assert_eq!(fake_b.config(), SAMPLE, "B 配置未被改");
    let _ = v;

    // !changed 分支也先核身份
    let (preview2, v) = fx.preview(&[id], "nomatch-xyz", "x").await;
    assert_eq!(v["previews"][0]["changed"], json!(false), "{v}");
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute("DELETE FROM devices WHERE id=?1", [id])
            .unwrap();
    }
    let fake_c = spawn_fake(SAMPLE).await;
    fx.insert_explicit(id, &fake_c, "127.0.0.1", "devC", "cc:cc:cc:cc:cc:03");
    let (s, _, raw) = fx.write(&[id], "nomatch-xyz", "x", &preview2).await;
    assert_eq!(s, StatusCode::CONFLICT, "!changed 身份变化须 409: {raw}");
    assert_eq!(fake_c.writes(), 0);
}

#[tokio::test]
async fn p0_1_normal_once_concurrent_single_winner() {
    let fx = fixture().await;
    let fake = spawn_fake(SAMPLE).await;
    let id = fx.add_device(&fake, "127.0.0.1", "devA", "aa:aa:aa:aa:aa:01");
    let pattern = "\"name\":\"dev1\"";
    let replacement = "\"name\":\"node1\"";
    let (preview_id, _) = fx.preview(&[id], pattern, replacement).await;

    let spawn_write = |fx: &Fixture, pid: String| {
        let app = fx.app.clone();
        let cookie = fx.cookie.clone();
        let csrf = fx.csrf.clone();
        tokio::spawn(async move {
            let body = json!({"device_ids": [id], "pattern": pattern,
                              "replacement": replacement, "flags": "",
                              "preview_id": pid});
            let (s, _, _) = send(
                &app,
                req(
                    Method::POST,
                    "/api/devices/batch/config/write",
                    Some(body.to_string()),
                    Some(&cookie),
                    Some(&csrf),
                ),
            )
            .await;
            s
        })
    };
    let h1 = spawn_write(&fx, preview_id.clone());
    let h2 = spawn_write(&fx, preview_id.clone());
    let mut statuses = vec![h1.await.unwrap(), h2.await.unwrap()];
    statuses.sort();
    assert_eq!(
        statuses,
        vec![StatusCode::OK, StatusCode::CONFLICT],
        "并发消费单胜者"
    );
    assert_eq!(fake.writes(), 1, "只写一次");
    assert!(fake.config().contains("\"name\":\"node1\""));
    // 已消费再用 -> 409
    let (s, _, _) = fx.write(&[id], pattern, replacement, &preview_id).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(fake.writes(), 1);
}

// ---------- P0-2 ----------

#[tokio::test]
async fn p0_2_ip_only_rescan_rotates_unconfirmed_old_preview_dead() {
    let fx = fixture().await;
    let fake = spawn_fake(SAMPLE).await; // dev_id=None：stat/readcard 无 devId
    let id = fx.add_device(&fake, "127.0.0.1", "realdev1", "aa:aa:aa:aa:aa:09");
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute(
            "UPDATE devices SET alias='keepme', grp='shop' WHERE id=?1",
            [id],
        )
        .unwrap();
    }
    let before = fx.state.db.get_device(id).unwrap().unwrap();
    let pattern = "\"name\":\"dev1\"";
    let (preview_id, _) = fx.preview(&[id], pattern, "\"name\":\"node1\"").await;

    let st = fx
        .scan_and_wait(json!({
            "cidr": "127.0.0.1/32", "port": fake.port,
            "user": "admin", "password": "mock-pass",
        }))
        .await;
    assert_eq!(st["status"], "done", "{st}");
    let after = fx.state.db.get_device(id).unwrap().unwrap();
    assert_ne!(
        after.instance_id, before.instance_id,
        "同 IP 无 devId 无 MAC 佐证重扫 instance 必须变化"
    );
    assert_eq!(
        fx.sql_i64("SELECT identity_unconfirmed FROM devices WHERE id=?1", id),
        1,
        "标身份未确认"
    );
    assert_eq!(after.alias, "", "不继承旧 alias");
    assert_eq!(after.grp, "auto", "不继承旧 group");
    assert_eq!(after.dev_id, "127.0.0.1", "不继承旧 devId（ip 占位）");
    assert_ne!(after.mac, "aa:aa:aa:aa:aa:09", "不继承旧 mac");

    // 旧预览失效：409 零写入
    let (s, _, raw) = fx
        .write(&[id], pattern, "\"name\":\"node1\"", &preview_id)
        .await;
    assert_eq!(s, StatusCode::CONFLICT, "旧预览须失效: {raw}");
    assert_eq!(fake.writes(), 0);
}

#[tokio::test]
async fn p0_2_devid_corroborated_rescan_keeps_instance() {
    let fx = fixture().await;
    let fake = spawn_fake(SAMPLE).await;
    *fake.state.dev_id.lock().unwrap() = Some("realdev1".into());
    let id = fx.add_device(&fake, "127.0.0.1", "realdev1", "aa:aa:aa:aa:aa:09");
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute(
            "UPDATE devices SET alias='keepme', grp='shop' WHERE id=?1",
            [id],
        )
        .unwrap();
    }
    let before = fx.state.db.get_device(id).unwrap().unwrap();
    let st = fx
        .scan_and_wait(json!({
            "cidr": "127.0.0.1/32", "port": fake.port,
            "user": "admin", "password": "mock-pass",
        }))
        .await;
    assert_eq!(st["status"], "done", "{st}");
    let after = fx.state.db.get_device(id).unwrap().unwrap();
    assert_eq!(after.instance_id, before.instance_id, "有 devId 佐证不变");
    assert_eq!(after.alias, "keepme");
    assert_eq!(after.grp, "shop");
    assert_eq!(
        fx.sql_i64("SELECT identity_unconfirmed FROM devices WHERE id=?1", id),
        0
    );
}

// ---------- P1-1 / P1-8 ----------

#[tokio::test]
async fn p1_1_confirm_gates_and_p1_8_delete_ok_semantics() {
    let fx = fixture().await;
    let fake = spawn_fake(SAMPLE).await;
    *fake.state.forward_resp.lock().unwrap() = (200, "{\"success\":true}".into());
    *fake.state.forward_persist.lock().unwrap() = true;
    let id = fx.add_device(&fake, "127.0.0.1", "devA", "aa:aa:aa:aa:aa:01");
    let hits0 = fake.hits();

    // 增强转发无 preview_id -> 400 零请求
    let (s, _, raw) = fx
        .post(
            "/api/devices/batch/enhanced-forward",
            json!({"device_ids": [id], "forward_method": "99",
                   "forwardUrl": "https://new.example.com/hook"}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{raw}");
    // 普通转发无 confirm -> 400 零请求
    let (s, _, raw) = fx
        .post(
            "/api/devices/batch/forward",
            json!({"device_ids": [id], "forwardUrl": "https://new.example.com/hook"}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{raw}");
    assert_eq!(fake.hits(), hits0, "无门时设备零请求");

    // 普通转发带 confirm:true -> 执行
    let (s, v, raw) = fx
        .post(
            "/api/devices/batch/forward",
            json!({"device_ids": [id], "expected_instances":{(id.to_string()):fx.state.db.get_device(id).unwrap().unwrap().instance_id},"forwardUrl": "https://new.example.com/hook",
                   "confirm": true}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{raw}");
    assert_eq!(v["results"][0]["status"], json!("ok"), "{raw}");

    // 批量删除无 confirm -> 400 且设备还在
    let instance = fx.state.db.get_device(id).unwrap().unwrap().instance_id;
    let (s, _, raw) = fx
        .post(
            "/api/devices/batch/delete",
            json!({"device_ids": [id],"expected_instances":{(id.to_string()):instance}}),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{raw}");
    assert!(fx.state.db.get_device(id).unwrap().is_some());

    // 全缺失 + confirm -> 顶层 ok:false（P1-8）
    let (s, v, raw) = fx
        .post(
            "/api/devices/batch/delete",
            json!({"device_ids": [9001, 9002],"expected_instances":{"9001":"old1","9002":"old2"}, "confirm": true}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], json!(false), "全缺失顶层 ok 须 false: {raw}");
    assert_eq!(v["deleted"], json!(0));

    // 带 confirm 删除 -> ok:true
    let (s, v, raw) = fx
        .post(
            "/api/devices/batch/delete",
            json!({"device_ids": [id],"expected_instances":{(id.to_string()):instance}, "confirm": true}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], json!(true), "{raw}");
    assert_eq!(v["deleted"], json!(1));
    assert!(fx.state.db.get_device(id).unwrap().is_none());
}

// ---------- P1-3 ----------

async fn forward_case(config: &str, persist: bool, target: &str) -> Value {
    let fx = fixture().await;
    let fake = spawn_fake(config).await;
    *fake.state.forward_persist.lock().unwrap() = persist;
    // forward_resp 默认 {}（无明确成功标记，走回读判定）
    let id = fx.add_device(&fake, "127.0.0.1", "devA", "aa:aa:aa:aa:aa:01");
    let (s, v, raw) = fx
        .post(
            "/api/devices/batch/forward",
            json!({"device_ids": [id], "expected_instances":{(id.to_string()):fx.state.db.get_device(id).unwrap().unwrap().instance_id},"forwardUrl": target, "confirm": true}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{raw}");
    v["results"][0].clone()
}

#[tokio::test]
async fn p1_3_readback_baseline_diff_not_substring() {
    let target = "https://new.example.com/hook";
    // 基线旧值 + 设备真落库 -> verified
    let r = forward_case(SAMPLE, true, target).await;
    assert_eq!(r["status"], json!("ok"), "{r}");
    assert_eq!(r["verified"], json!("readback"), "{r}");

    // 保存前已是目标值 + 设备未落库（保存失败形态）-> 不假确认
    let cfg = format!(
        "{{\"wps\":\"x\",\"uip\":\"192.168.1.1\",\"method\":99,\"notifyUrl\":\"\",\"forwardUrl\":\"{target}\"}}\n~~--==~~--==\nt"
    );
    let r = forward_case(&cfg, false, target).await;
    assert_eq!(
        r["status"],
        json!("unconfirmed"),
        "已是目标值不得 verified: {r}"
    );
    assert!(
        r["error"].as_str().unwrap_or("").contains("保存前已是该值"),
        "{r}"
    );

    // 目标值只是更长字符串的子串 -> 不假确认
    let cfg = format!(
        "{{\"wps\":\"x\",\"uip\":\"192.168.1.1\",\"forwardUrl\":\"https://wrap.example.com/?u={target}\"}}\n~~--==~~--==\nt"
    );
    let r = forward_case(&cfg, false, target).await;
    assert_eq!(r["status"], json!("unconfirmed"), "子串不得 verified: {r}");

    // method=0：无可回读字段 + 无明确成功标记 -> unconfirmed 并说明
    let fx = fixture().await;
    let fake = spawn_fake(SAMPLE).await;
    let id = fx.add_device(&fake, "127.0.0.1", "devA", "aa:aa:aa:aa:aa:01");
    let (s, v, raw) = fx
        .post(
            "/api/devices/batch/enhanced-forward/preview",
            json!({"device_ids": [id], "forward_method": "0"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{raw}");
    let pid = v["preview_id"].as_str().unwrap().to_string();
    let (s, v, raw) = fx
        .post(
            "/api/devices/batch/enhanced-forward",
            json!({"device_ids": [id], "forward_method": "0", "preview_id": pid}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{raw}");
    let r = &v["results"][0];
    assert_eq!(r["status"], json!("unconfirmed"), "method=0: {raw}");
    assert!(
        r["error"].as_str().unwrap_or("").contains("回读未确认"),
        "{raw}"
    );
}

// ---------- P1-5 ----------

#[tokio::test]
async fn p1_5_rollback_conflict_and_normal_rollback() {
    // 冲突：写入后设备配置被第三方改成第三值，回滚不覆盖
    let fx = fixture().await;
    let fake = spawn_fake(SAMPLE).await;
    let third = "{\"wps\":\"wifi-secret-123\",\"uip\":\"192.168.1.1\",\"name\":\"third\"}\n~~--==~~--==\nold-template";
    *fake.state.mutate_after_write.lock().unwrap() = Some(third.to_string());
    let id = fx.add_device(&fake, "127.0.0.1", "devA", "aa:aa:aa:aa:aa:01");
    let pattern = "\"name\":\"dev1\"";
    let (pid, _) = fx.preview(&[id], pattern, "\"name\":\"node1\"").await;
    let (s, v, raw) = fx.write(&[id], pattern, "\"name\":\"node1\"", &pid).await;
    assert_eq!(s, StatusCode::OK, "{raw}");
    let r = &v["results"][0];
    assert_eq!(r["ok"], json!(false), "{raw}");
    assert_eq!(r["rollback"], json!("conflict"), "{raw}");
    assert_eq!(r["rolled_back"], json!(false), "{raw}");
    assert_eq!(fake.config(), third, "冲突时不覆盖新写入");
    let snap_status: String = {
        let conn = fx.state.db.0.lock().unwrap();
        conn.query_row(
            "SELECT status FROM config_snapshots ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(snap_status, "rollback_conflict");

    // 正常回滚：回读污染一次，当前值=replaced 时写回 original
    let fx = fixture().await;
    let fake = spawn_fake(SAMPLE).await;
    *fake.state.corrupt_after_write.lock().unwrap() = true;
    let id = fx.add_device(&fake, "127.0.0.1", "devA", "aa:aa:aa:aa:aa:01");
    let (pid, _) = fx.preview(&[id], pattern, "\"name\":\"node1\"").await;
    let (s, v, raw) = fx.write(&[id], pattern, "\"name\":\"node1\"", &pid).await;
    assert_eq!(s, StatusCode::OK, "{raw}");
    let r = &v["results"][0];
    assert_eq!(r["ok"], json!(false), "{raw}");
    assert_eq!(r["rollback"], json!("ok"), "{raw}");
    assert_eq!(fake.config(), SAMPLE, "回滚恢复原配置");
}

// ---------- P1-2 ----------

#[tokio::test]
async fn p1_2_queued_device_replaced_not_written() {
    // 外部持 per-device 锁模拟在途写入排队：消费预览后、真正
    // 执行前设备身份被替换，锁内复核必须拦截且零写入。
    let fx = fixture().await;
    let fake = spawn_fake(SAMPLE).await;
    let id = fx.add_device(&fake, "127.0.0.1", "devA", "aa:aa:aa:aa:aa:01");
    let pattern = "\"name\":\"dev1\"";
    let replacement = "\"name\":\"node1\"";
    let (pid, pv) = fx.preview(&[id], pattern, replacement).await;
    assert_eq!(pv["previews"][0]["ok"], json!(true), "{pv}");

    let guard = lvyou_smsweb_rust::db::device_write_lock(id)
        .lock_owned()
        .await;
    let app = fx.app.clone();
    let cookie = fx.cookie.clone();
    let csrf = fx.csrf.clone();
    let body = json!({"device_ids": [id], "pattern": pattern,
                      "replacement": replacement, "flags": "", "preview_id": pid});
    let handle = tokio::spawn(async move {
        send(
            &app,
            req(
                Method::POST,
                "/api/devices/batch/config/write",
                Some(body.to_string()),
                Some(&cookie),
                Some(&csrf),
            ),
        )
        .await
    });
    // 等写入任务消费预览并堵在 per-device 锁上，再替换身份
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute(
            "UPDATE devices SET instance_id=?2 WHERE id=?1",
            rusqlite::params![id, lvyou_smsweb_rust::db::new_instance_id()],
        )
        .unwrap();
    }
    drop(guard);
    let (s, _, raw) = handle.await.unwrap();
    assert_eq!(s, StatusCode::OK, "{raw}");
    let v: Value = serde_json::from_str(&raw).unwrap();
    let r = &v["results"][0];
    assert_eq!(r["ok"], json!(false), "被替换台不写入: {raw}");
    assert!(
        r["error"].as_str().unwrap_or("").contains("身份已变化"),
        "{raw}"
    );
    assert_eq!(fake.writes(), 0);
}

// ---------- P1-7 ----------

#[test]
fn p1_7_autoincrement_migration_legacy_db() {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-v521a-db-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("data.db");
    {
        // v3 形态旧库：devices 无 AUTOINCREMENT、user_version=3，
        // 历史表引用已删设备 id=5（devices 最大 id 只有 3）
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE devices (
                 id INTEGER PRIMARY KEY, devId VARCHAR(128) UNIQUE,
                 grp VARCHAR(64) DEFAULT 'auto', ip VARCHAR(45) NOT NULL UNIQUE,
                 port INTEGER DEFAULT 80, mac VARCHAR(32) UNIQUE,
                 user VARCHAR(64) DEFAULT '', passwd VARCHAR(64) DEFAULT '',
                 status VARCHAR(32) DEFAULT 'unknown', lastSeen BIGINT DEFAULT 0,
                 sim1number VARCHAR(32) DEFAULT '', sim1operator VARCHAR(64) DEFAULT '',
                 sim1signal INTEGER DEFAULT 0, sim2number VARCHAR(32) DEFAULT '',
                 sim2operator VARCHAR(64) DEFAULT '', sim2signal INTEGER DEFAULT 0,
                 token TEXT DEFAULT '', firmware_version VARCHAR(64) DEFAULT '',
                 alias VARCHAR(128) DEFAULT '', created VARCHAR(32) DEFAULT '',
                 instance_id TEXT DEFAULT '', last_seen_source TEXT DEFAULT '',
                 last_heartbeat_ts BIGINT DEFAULT 0);
             INSERT INTO devices(id,devId,ip,alias,instance_id)
                 VALUES(3,'legacydev','192.168.1.20','old','inst-legacy-3');
             CREATE TABLE config_snapshots (id INTEGER PRIMARY KEY AUTOINCREMENT,
                 device_id INTEGER, original_config TEXT DEFAULT '');
             INSERT INTO config_snapshots(device_id,original_config) VALUES(5,'history');
             PRAGMA user_version=3;",
        )
        .unwrap();
    }
    for round in 0..2 {
        let db = Db::open(&path).unwrap();
        let dev = db.get_device(3).unwrap().expect("旧行保留");
        assert_eq!(dev.alias, "old", "round {round}");
        assert_eq!(dev.instance_id, "inst-legacy-3", "round {round}");
        let conn = db.0.lock().unwrap();
        let sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='devices'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            sql.to_ascii_uppercase().contains("AUTOINCREMENT"),
            "round {round}: {sql}"
        );
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 4, "round {round}");
        drop(conn);
        if round == 0 {
            // 新 id 必须越过历史引用的 5，不得复用
            let id_new = db
                .insert_device(&NewDevice {
                    dev_id: "newdev".into(),
                    ip: "192.168.1.21".into(),
                    user: "admin".into(),
                    passwd: "mock-pass".into(),
                    ..Default::default()
                })
                .unwrap();
            assert!(id_new > 5, "新 id={id_new} 不得与历史 device_id=5 串台");
            {
                let conn = db.0.lock().unwrap();
                conn.execute("DELETE FROM devices WHERE id=?1", [id_new])
                    .unwrap();
            }
            let id_new2 = db
                .insert_device(&NewDevice {
                    dev_id: "newdev2".into(),
                    ip: "192.168.1.22".into(),
                    user: "admin".into(),
                    passwd: "mock-pass".into(),
                    ..Default::default()
                })
                .unwrap();
            assert!(id_new2 > id_new, "删除后 id 不复用: {id_new} -> {id_new2}");
        }
    }
    // 新库直接 AUTOINCREMENT
    let fresh = dir.join("fresh.db");
    let db = Db::open(&fresh).unwrap();
    let conn = db.0.lock().unwrap();
    let sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='devices'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(sql.to_ascii_uppercase().contains("AUTOINCREMENT"), "{sql}");
}
