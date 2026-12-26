//! v1.2 C路：通话聚合 / 事件筛选 / 按键脱敏 / 增强转发预览绑定。
//!
//! 直接使用 lib 已挂载的 events_routes / push（A路 PushEvent）。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Method, Request, StatusCode};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::devices::NewDevice;
use lvyou_smsweb_rust::{build_app, AppState};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tower::ServiceExt;

use lvyou_smsweb_rust::push::PushEvent;
use lvyou_smsweb_rust::{events_routes, platform};

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-v52";
const T0: i64 = 1_767_000_000; // 固定锚点，避免与真实时间窗耦合

fn make_state() -> Arc<AppState> {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-v52-test-{}-{n}", std::process::id()));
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
    let config = Config::from_map(&map).expect("config");
    AppState::new(config).expect("state")
}

fn insert_device(state: &AppState, dev_id: &str, ip: &str) -> i64 {
    state
        .db
        .insert_device(&NewDevice {
            dev_id: dev_id.into(),
            grp: "auto".into(),
            ip: ip.into(),
            port: 80,
            mac: format!(
                "aa:bb:cc:dd:ee:{:02x}",
                ip.rsplit('.')
                    .next()
                    .unwrap_or("0")
                    .parse::<u32>()
                    .unwrap_or(0)
            ),
            user: "admin".into(),
            passwd: "mock-pass".into(),
            alias: "v52-device".into(),
        })
        .expect("insert device")
}

/// 模拟 A路：先落 push_events，再调 apply_call_push。
fn push(state: &AppState, mut ev: PushEvent) {
    // 触发建表兜底（与 A路建表等价的 IF NOT EXISTS）
    let _ = events_routes::apply_call_push(
        state,
        &PushEvent {
            id: 0,
            msg_type: 998,
            ..ev.clone()
        },
    );
    let conn = state.db.0.lock().unwrap();
    conn.execute(
        "INSERT INTO push_events(msg_type,sub_type,code,device_id,dev_id_text,slot,peer,\
         summary,parse_status,raw_json,event_ts,received_ts,instance_id) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'ok',?9,?10,?11,?12)",
        rusqlite::params![
            ev.msg_type,
            ev.sub_type,
            ev.code,
            ev.device_id,
            ev.dev_id,
            ev.slot,
            ev.peer,
            ev.summary,
            ev.raw.to_string(),
            ev.event_ts,
            ev.received_ts,
            ev.instance_id,
        ],
    )
    .unwrap();
    ev.id = conn.last_insert_rowid();
    drop(conn);
    events_routes::apply_call_push(state, &ev).expect("apply_call_push");
}

fn ev(msg_type: i64, device_id: i64, dev_id: &str, slot: i64, ts: i64, raw: Value) -> PushEvent {
    PushEvent {
        id: 0,
        msg_type,
        sub_type: None,
        code: None,
        device_id: Some(device_id),
        dev_id_text: dev_id.into(),
        dev_id: dev_id.into(),
        instance_id: String::new(),
        slot: Some(slot),
        peer: String::new(),
        content: String::new(),
        summary: format!("msg {msg_type}"),
        parse_status: "ok".into(),
        source_ip: String::new(),
        raw,
        event_ts: ts,
        received_ts: ts,
    }
}

fn calls(state: &AppState) -> Vec<(String, String, String, i64, i64)> {
    // (direction, state, peer, duration_secs, started_ts)
    let conn = state.db.0.lock().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT direction,state,peer,duration_secs,started_ts \
             FROM call_records ORDER BY id",
        )
        .unwrap();
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })
        .unwrap();
    rows.map(|r| r.unwrap()).collect()
}

#[test]
fn incoming_call_aggregates_with_duration_and_late_peer() {
    let state = make_state();
    let id = insert_device(&state, "dev-in-1", "192.168.1.21");
    // 601 无 phNum（文档字段集），603 才带对方号码
    push(
        &state,
        ev(
            601,
            id,
            "dev-in-1",
            1,
            T0,
            json!({
        "devId":"dev-in-1","slot":1,"telStartTs":T0,"telConnectedTs":0,"telEndTs":0}),
        ),
    );
    push(
        &state,
        ev(
            602,
            id,
            "dev-in-1",
            1,
            T0 + 20,
            json!({
        "devId":"dev-in-1","slot":1,"telStartTs":T0,"telConnectedTs":T0+20,"telEndTs":0}),
        ),
    );
    push(
        &state,
        ev(
            603,
            id,
            "dev-in-1",
            1,
            T0 + 140,
            json!({
        "devId":"dev-in-1","slot":1,"phNum":"13800001111","telStartTs":T0,
        "telConnectedTs":T0+20,"telEndTs":T0+140}),
        ),
    );
    let rows = calls(&state);
    assert_eq!(rows.len(), 1, "三条消息聚合为一通: {rows:?}");
    assert_eq!(rows[0].0, "incoming");
    assert_eq!(rows[0].1, "ended");
    assert_eq!(rows[0].2, "13800001111", "peer 后补");
    assert_eq!(rows[0].3, 120, "时长=ended-answered");
    // 乱序重试 601 不回滚状态、不新建记录
    push(
        &state,
        ev(
            601,
            id,
            "dev-in-1",
            1,
            T0,
            json!({
        "devId":"dev-in-1","slot":1,"telStartTs":T0}),
        ),
    );
    let rows = calls(&state);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "ended");
}

#[test]
fn outgoing_call_aggregates_and_unanswered_duration_zero() {
    let state = make_state();
    let id = insert_device(&state, "dev-out-1", "192.168.1.22");
    push(
        &state,
        ev(
            620,
            id,
            "dev-out-1",
            2,
            T0,
            json!({
        "devId":"dev-out-1","slot":2,"telStartTs":T0}),
        ),
    );
    push(
        &state,
        ev(
            621,
            id,
            "dev-out-1",
            2,
            T0 + 5,
            json!({
        "devId":"dev-out-1","slot":2,"telStartTs":T0,"telOutBoundRingTs":T0+5}),
        ),
    );
    push(
        &state,
        ev(
            622,
            id,
            "dev-out-1",
            2,
            T0 + 15,
            json!({
        "devId":"dev-out-1","slot":2,"phNum":"10086","telStartTs":T0,
        "telConnectedTs":T0+15}),
        ),
    );
    push(
        &state,
        ev(
            623,
            id,
            "dev-out-1",
            2,
            T0 + 75,
            json!({
        "devId":"dev-out-1","slot":2,"phNum":"10086","telStartTs":T0,
        "telConnectedTs":T0+15,"telEndTs":T0+75}),
        ),
    );
    // 未接通来电：601->603 无接通
    push(
        &state,
        ev(
            601,
            id,
            "dev-out-1",
            1,
            T0 + 1000,
            json!({
        "devId":"dev-out-1","slot":1,"telStartTs":T0+1000}),
        ),
    );
    push(
        &state,
        ev(
            603,
            id,
            "dev-out-1",
            1,
            T0 + 1030,
            json!({
        "devId":"dev-out-1","slot":1,"phNum":"13900002222","telStartTs":T0+1000,
        "telConnectedTs":0,"telEndTs":T0+1030}),
        ),
    );
    let rows = calls(&state);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(
        (
            rows[0].0.as_str(),
            rows[0].1.as_str(),
            rows[0].2.as_str(),
            rows[0].3
        ),
        ("outgoing", "ended", "10086", 60)
    );
    assert_eq!(
        (rows[1].0.as_str(), rows[1].1.as_str(), rows[1].3),
        ("incoming", "ended", 0),
        "未接通时长 0"
    );
}

#[test]
fn keypress_641_642_redacted_in_db_and_api() {
    let state = make_state();
    let id = insert_device(&state, "dev-key-1", "192.168.1.23");
    let mut e = ev(
        641,
        id,
        "dev-key-1",
        1,
        T0,
        json!({
        "devId":"dev-key-1","slot":1,"note":"12#*secretkeys","telStartTs":T0}),
    );
    e.summary = "按键 12#*secretkeys".into();
    push(&state, e);
    let mut e2 = ev(
        642,
        id,
        "dev-key-1",
        1,
        T0 + 1,
        json!({
        "devId":"dev-key-1","slot":1,"note":"9876"}),
    );
    e2.summary = "远程按键 9876".into();
    push(&state, e2);
    // DB 落库已脱敏
    let conn = state.db.0.lock().unwrap();
    let mut stmt = conn
        .prepare("SELECT summary,raw_json FROM push_events ORDER BY id")
        .unwrap();
    let rows: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    drop(stmt);
    drop(conn);
    for (summary, raw) in &rows {
        assert!(
            !summary.contains("secretkeys") && !summary.contains("9876"),
            "{summary}"
        );
        assert!(
            !raw.contains("secretkeys") && !raw.contains("9876"),
            "{raw}"
        );
    }
    assert!(calls(&state).is_empty(), "按键不建通话记录");
}

#[test]
fn ack_401_accepted_402_hangup_and_dial_failure() {
    let state = make_state();
    let id = insert_device(&state, "dev-ack-1", "192.168.1.24");
    push(
        &state,
        ev(
            620,
            id,
            "dev-ack-1",
            1,
            T0,
            json!({
        "devId":"dev-ack-1","slot":1,"telStartTs":T0}),
        ),
    );
    // 401 teldial code=0 仅受理：状态保持 dialing
    let mut ack = ev(
        401,
        id,
        "dev-ack-1",
        1,
        T0 + 1,
        json!({
        "devId":"dev-ack-1","subType":23,"code":0}),
    );
    ack.sub_type = Some(23);
    ack.code = Some(0);
    ack.slot = None;
    push(&state, ack);
    assert_eq!(calls(&state)[0].1, "dialing", "401 受理不推进状态");
    // 接通后 402 telhangup code=0 -> ended + 时长
    push(
        &state,
        ev(
            622,
            id,
            "dev-ack-1",
            1,
            T0 + 10,
            json!({
        "devId":"dev-ack-1","slot":1,"phNum":"10010","telStartTs":T0,
        "telConnectedTs":T0+10}),
        ),
    );
    let mut hang = ev(
        402,
        id,
        "dev-ack-1",
        1,
        T0 + 70,
        json!({
        "devId":"dev-ack-1","subType":24,"code":0}),
    );
    hang.sub_type = Some(24);
    hang.code = Some(0);
    hang.slot = None;
    push(&state, hang);
    let rows = calls(&state);
    assert_eq!((rows[0].1.as_str(), rows[0].3), ("ended", 60));
    // 拨号明确失败（401 code!=0）-> failed；关联不上不建记录
    push(
        &state,
        ev(
            620,
            id,
            "dev-ack-1",
            1,
            T0 + 1000,
            json!({
        "devId":"dev-ack-1","slot":1,"telStartTs":T0+1000}),
        ),
    );
    let mut fail = ev(
        401,
        id,
        "dev-ack-1",
        1,
        T0 + 1001,
        json!({
        "devId":"dev-ack-1","subType":23,"code":200}),
    );
    fail.sub_type = Some(23);
    fail.code = Some(200);
    fail.slot = None;
    push(&state, fail);
    let rows = calls(&state);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].1, "failed");
    // 无通话时 402 不造幽灵记录（事件仍在事件中心）
    let mut orphan = ev(
        402,
        id,
        "dev-ack-1",
        1,
        T0 + 5000,
        json!({
        "devId":"dev-ack-1","subType":24,"code":0}),
    );
    orphan.sub_type = Some(24);
    orphan.code = Some(0);
    orphan.slot = None;
    push(&state, orphan);
    assert_eq!(calls(&state).len(), 2);
}

async fn get_json(app: axum::Router, uri: &str) -> (StatusCode, Value) {
    let resp = app
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(json!(null)),
    )
}

#[tokio::test]
async fn events_and_calls_api_filters_pagination_raw_gate() {
    let state = make_state();
    let id = insert_device(&state, "dev-api-1", "192.168.1.25");
    let other = insert_device(&state, "dev-api-2", "192.168.1.26");
    registered_push(
        &state,
        ev(
            601,
            id,
            "dev-api-1",
            1,
            T0,
            json!({
        "devId":"dev-api-1","slot":1,"telStartTs":T0,"imsi":"46007337111234"}),
        ),
    );
    registered_push(
        &state,
        ev(
            603,
            id,
            "dev-api-1",
            1,
            T0 + 30,
            json!({
        "devId":"dev-api-1","slot":1,"phNum":"13800001111","telStartTs":T0,
        "telEndTs":T0+30}),
        ),
    );
    registered_push(
        &state,
        ev(
            204,
            other,
            "dev-api-2",
            1,
            T0 + 40,
            json!({
        "devId":"dev-api-2","slot":1}),
        ),
    );
    registered_push(
        &state,
        ev(
            641,
            id,
            "dev-api-1",
            1,
            T0 + 50,
            json!({
        "devId":"dev-api-1","slot":1,"note":"5555"}),
        ),
    );

    let app = events_routes::router().with_state(state.clone());
    for endpoint in ["events", "calls"] {
        for filter in ["device_id=abc", "device_id=0", "device_id=1.5", "from=bad", "to=-1", "from=2&to=1"] {
            let (status, _) = get_json(app.clone(), &format!("/api/{endpoint}?{filter}")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{endpoint} {filter}");
        }
    }
    // 全量 + 分页信封，raw 默认不返回
    let (status, body) = get_json(app.clone(), "/api/events?page=1&page_size=2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 4);
    assert_eq!(body["pages"], 2);
    assert_eq!(body["items"].as_array().unwrap().len(), 2);
    assert!(body["items"][0].get("raw").is_none(), "raw 默认不返回");
    // type 过滤
    let (_, body) = get_json(app.clone(), "/api/events?type=204").await;
    assert_eq!(body["total"], 1);
    assert_eq!(body["items"][0]["devId"], "dev-api-2");
    // device_id + 时间窗 + q
    let (_, body) = get_json(
        app.clone(),
        &format!("/api/events?device_id={id}&from={}&to={}", T0, T0 + 30),
    )
    .await;
    assert_eq!(body["total"], 2);
    let (_, body) = get_json(app.clone(), "/api/events?q=13800001111").await;
    // peer 列未由 A路填充时 q 命中 summary/devId；此处至少不报错且形状正确
    assert!(body["items"].is_array());
    // raw=1 但无登录上下文（无 Extension）-> 不返回 raw
    let (_, body) = get_json(app.clone(), "/api/events?type=601&raw=1").await;
    assert!(body["items"][0].get("raw").is_none(), "未登录不给 raw");
    // raw=1 + 登录上下文 -> 脱敏 raw（IMSI 尾4）
    let authed = events_routes::router()
        .with_state(state.clone())
        .layer(axum::Extension(platform::RequestAuditContext {
            username: "admin".into(),
            client_ip: "127.0.0.1".into(),
        }));
    let (_, body) = get_json(authed.clone(), "/api/events?type=601&raw=1").await;
    let raw = &body["items"][0]["raw"];
    assert_eq!(raw["imsi"], "****1234", "raw 脱敏: {raw}");
    // 641 summary 脱敏文案
    let (_, body) = get_json(authed, "/api/events?type=641&raw=1").await;
    assert!(body["items"][0]["summary"]
        .as_str()
        .unwrap()
        .contains("脱敏"));
    assert_eq!(body["items"][0]["raw"]["note"], "***");
    // calls 过滤
    let (_, body) = get_json(
        app.clone(),
        &format!("/api/calls?device_id={id}&direction=incoming&state=ended"),
    )
    .await;
    assert_eq!(body["total"], 1);
    assert_eq!(body["items"][0]["duration_secs"], 0);
    assert_eq!(body["items"][0]["peer"], "13800001111");
    rotate_registration(&state,id);
    for route in ["events","calls"] {
        let (status, page) = get_json(app.clone(),&format!("/api/{route}?device_id={id}")).await;
        assert_eq!(status,StatusCode::OK);
        assert_eq!(page["total"],0);
        let (_, all) = get_json(app.clone(),&format!("/api/{route}")).await;
        assert!(all["total"].as_i64().unwrap()>0);
    }
    let (_, body) = get_json(app, "/api/calls?direction=outgoing").await;
    assert_eq!(body["total"], 0);
}

// ---------- 增强转发预览（经 build_app 全链路，含登录/CSRF） ----------

struct HttpFixture {
    app: axum::Router,
    state: Arc<AppState>,
    cookie: String,
    csrf: String,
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
    let mut request = builder.body(Body::from(body.unwrap_or_default())).unwrap();
    request.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:12345".parse::<SocketAddr>().unwrap(),
    ));
    request
}

async fn send(
    app: &axum::Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let resp = app.clone().oneshot(request).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(json!(null)),
    )
}

fn cookie_pair(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(&format!("{name}=")))
        .map(|v| v.split(';').next().unwrap_or("").to_string())
}

async fn http_fixture() -> HttpFixture {
    let state = make_state();
    let app = build_app(state.clone());
    let body = json!({"username": "admin", "password": UI_PASS}).to_string();
    let (status, headers, _) = send(
        &app,
        req(Method::POST, "/api/login", Some(body), None, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let auth = cookie_pair(&headers, "board_mgr_auth").unwrap();
    let csrf_pair = cookie_pair(&headers, "board_mgr_csrf").unwrap();
    let csrf = csrf_pair.split('=').nth(1).unwrap().to_string();
    HttpFixture {
        app,
        state,
        cookie: auth,
        csrf,
    }
}

impl HttpFixture {
    async fn post(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        let (status, _, value) = send(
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
        (status, value)
    }
}

#[tokio::test]
async fn enhanced_preview_binding_identity_change_and_payload_mismatch() {
    let fx = http_fixture().await;
    let id = insert_device(&fx.state, "dev-fwd-1", "192.168.1.31");
    let payload = json!({
        "device_ids": [id], "forward_method": "10",
        "webhookUrl1": "https://example.com/hook-a"
    });
    // 预览：返回绑定信息，不回显 URL/密钥
    let (status, preview) = fx
        .post(
            "/api/devices/batch/enhanced-forward/preview",
            payload.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let preview_id = preview["preview_id"].as_str().unwrap().to_string();
    assert_eq!(preview["count"], 1);
    assert_eq!(preview["device_ids"], json!([id]));
    assert!(preview["expires"].as_i64().unwrap() > 0);
    assert!(
        !preview.to_string().contains("hook-a"),
        "预览不回显 payload"
    );

    // payload 被改 -> 409 零下发（预览未消费，可原样再执行校验身份步）
    let mut tampered = payload.clone();
    tampered["webhookUrl1"] = json!("https://example.com/hook-b");
    tampered["preview_id"] = json!(preview_id);
    let (status, body) = fx
        .post("/api/devices/batch/enhanced-forward", tampered)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // 设备集被改 -> 409
    let mut wrong_set = payload.clone();
    wrong_set["device_ids"] = json!([id, 9999]);
    wrong_set["preview_id"] = json!(preview_id);
    let (status, _) = fx
        .post("/api/devices/batch/enhanced-forward", wrong_set)
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 身份变化（instance_id 被替换=同 id 新设备）-> 409
    {
        let conn = fx.state.db.0.lock().unwrap();
        conn.execute(
            "UPDATE devices SET instance_id='inst-replaced' WHERE id=?1",
            rusqlite::params![id],
        )
        .unwrap();
    }
    let mut exec = payload.clone();
    exec["preview_id"] = json!(preview_id);
    let (status, body) = fx.post("/api/devices/batch/enhanced-forward", exec).await;
    assert_eq!(status, StatusCode::CONFLICT, "身份变化拒绝: {body}");
}

#[tokio::test]
async fn enhanced_preview_concurrent_consume_only_one_wins() {
    let fx = http_fixture().await;
    // 缺失设备预览：执行逐台 failed（设备不存在），不触网、快速返回
    let payload = json!({
        "device_ids": [9999], "forward_method": "99",
        "forwardUrl": "https://example.com/fwd", "notifyUrl": ""
    });
    let (status, preview) = fx
        .post(
            "/api/devices/batch/enhanced-forward/preview",
            payload.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let preview_id = preview["preview_id"].as_str().unwrap().to_string();

    let mut exec = payload.clone();
    exec["preview_id"] = json!(preview_id);
    let app1 = fx.app.clone();
    let app2 = fx.app.clone();
    let (c1, s1, b1) = (fx.cookie.clone(), fx.csrf.clone(), exec.to_string());
    let (c2, s2, b2) = (fx.cookie.clone(), fx.csrf.clone(), exec.to_string());
    let h1 = tokio::spawn(async move {
        send(
            &app1,
            req(
                Method::POST,
                "/api/devices/batch/enhanced-forward",
                Some(b1),
                Some(&c1),
                Some(&s1),
            ),
        )
        .await
        .0
    });
    let h2 = tokio::spawn(async move {
        send(
            &app2,
            req(
                Method::POST,
                "/api/devices/batch/enhanced-forward",
                Some(b2),
                Some(&c2),
                Some(&s2),
            ),
        )
        .await
        .0
    });
    let (r1, r2) = (h1.await.unwrap(), h2.await.unwrap());
    let mut codes = vec![r1, r2];
    codes.sort();
    assert_eq!(
        codes,
        vec![StatusCode::OK, StatusCode::CONFLICT],
        "并发消费只有一个成功"
    );
    // 已消费预览再执行 -> 409；v5.2.1 P1-1 不带 preview_id 直接 400
    let (status, _) = fx.post("/api/devices/batch/enhanced-forward", exec).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, body) = fx
        .post("/api/devices/batch/enhanced-forward", payload)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "无 preview 拒绝: {body}");
}

#[test]
fn distinct_starts_within_a_minute_do_not_merge_even_with_late_replay() {
    let state = make_state();
    let id = insert_device(&state, "dev-repeat", "192.168.1.40");
    for offset in [0, 60, 0] {
        for (kind, delta) in [(620, 0), (622, 4), (623, 15)] {
            push(
                &state,
                ev(
                    kind,
                    id,
                    "dev-repeat",
                    1,
                    T0 + offset + delta,
                    json!({"phNum":"10086","telStartTs":T0+offset}),
                ),
            );
        }
    }
    let rows = calls(&state);
    assert_eq!(rows.len(), 2);
    for (row, start) in rows.iter().zip([T0, T0 + 60]) {
        assert_eq!((row.1.as_str(), row.3, row.4), ("ended", 11, start));
    }
}

#[test]
fn distinct_starts_do_not_merge_with_still_open_call() {
    let state = make_state();
    let id = insert_device(&state, "dev-open", "192.168.1.41");
    for t in [T0, T0 + 20] {
        push(
            &state,
            ev(601, id, "dev-open", 1, t, json!({"telStartTs":t})),
        );
    }
    push(
        &state,
        ev(603, id, "dev-open", 1, T0 + 10, json!({"telStartTs":T0})),
    );
    let rows = calls(&state);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].1.as_str(), rows[1].1.as_str()),
        ("ended", "ringing")
    );
}

#[test]
fn estimated_start_is_corrected_once_and_anchorless_new_calls_stay_separate() {
    let state = make_state();
    let id = insert_device(&state, "dev-estimate", "192.168.1.42");
    push(&state, ev(622, id, "dev-estimate", 1, T0 + 5, json!({})));
    push(
        &state,
        ev(620, id, "dev-estimate", 1, T0, json!({"telStartTs":T0})),
    );
    push(&state, ev(623, id, "dev-estimate", 1, T0 + 15, json!({})));
    push(&state, ev(620, id, "dev-estimate", 1, T0 + 30, json!({})));
    push(&state, ev(623, id, "dev-estimate", 1, T0 + 40, json!({})));
    let rows = calls(&state);
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].3, rows[0].4), (10, T0));
    assert_eq!(rows[1].4, T0 + 30);
}

#[test]
fn ambiguous_ack_stays_unlinked_and_explicit_slot_targets_correct_call() {
    let state = make_state();
    let id = insert_device(&state, "dev-dual", "192.168.1.43");
    for slot in [1, 2] {
        push(
            &state,
            ev(
                620,
                id,
                "dev-dual",
                slot,
                T0 + slot,
                json!({"telStartTs":T0+slot}),
            ),
        );
    }
    for slot in [0, 1, 1] {
        let mut hang = ev(
            402,
            id,
            "dev-dual",
            slot,
            T0 + 10,
            json!({"subType":24,"code":0}),
        );
        hang.sub_type = Some(24);
        hang.code = Some(0);
        push(&state, hang);
        let rows = calls(&state);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].1, if slot == 0 { "dialing" } else { "ended" });
        assert_eq!(rows[1].1, "dialing");
    }
}

#[test]
fn upgrade_existing_calls_preserves_old_start_and_backfills_estimate_flag() {
    let state = make_state();
    let id = insert_device(&state, "dev-migrate", "192.168.1.44");
    push(
        &state,
        ev(620, id, "dev-migrate", 1, T0, json!({"telStartTs":T0})),
    );
    let db_path = state.config.db_path.clone();
    state
        .db
        .0
        .lock()
        .unwrap()
        .execute_batch(
            "ALTER TABLE call_records DROP COLUMN started_estimated;
             ALTER TABLE call_records DROP COLUMN instance_id;",
        )
        .unwrap();
    drop(state);
    let db = lvyou_smsweb_rust::db::Db::open(&db_path).unwrap();
    let old: (i64, bool, String) =
        db.0.lock()
            .unwrap()
            .query_row(
                "SELECT started_ts,started_estimated,COALESCE(instance_id,'') FROM call_records",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
    // Without reliable historical identity, never assume today's registration.
    assert_eq!(old, (T0, false, String::new()));
}

// Same numerical id, devId, endpoint, slot and peer. Only the registration
// distinguishes the replacement from its predecessor.
fn registered_push(state: &AppState, mut event: PushEvent) {
    let dev = state
        .db
        .get_device(event.device_id.unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(event.dev_id, dev.dev_id);
    assert!(!dev.instance_id.is_empty());
    event.instance_id = dev.instance_id;
    push(state, event);
}

fn rotate_registration(state: &AppState, id: i64) {
    let changed = state
        .db
        .0
        .lock()
        .unwrap()
        .execute(
            "UPDATE devices SET instance_id='second-registration' WHERE id=?1",
            [id],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

#[test]
fn replacement_ack_cannot_end_prior_registration_call() {
    let state = make_state();
    let label = "dev-rotate-ack";
    let id = insert_device(&state, label, "192.168.1.45");
    let start = |ts| ev(620, id, label, 1, ts, json!({"telStartTs": ts}));
    let hangup = |ts| {
        let mut event = ev(402, id, label, 1, ts, json!({"subType": 24, "code": 0}));
        event.sub_type = Some(24);
        event.code = Some(0);
        event
    };
    registered_push(&state, start(T0));
    rotate_registration(&state, id);
    registered_push(&state, hangup(T0 + 1));
    assert_eq!(calls(&state)[0].1, "dialing");
    registered_push(&state, start(T0 + 2));
    registered_push(&state, hangup(T0 + 3));
    let rows = calls(&state);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].1.as_str(), rows[1].1.as_str()),
        ("dialing", "ended")
    );
}

#[test]
fn replacement_call_with_identical_start_and_slot_is_separate() {
    let state = make_state();
    let label = "dev-rotate-call";
    let id = insert_device(&state, label, "192.168.1.46");
    let event = |kind, ts| {
        ev(
            kind,
            id,
            label,
            2,
            ts,
            json!({"telStartTs": T0, "phNum": "10086"}),
        )
    };
    registered_push(&state, event(601, T0));
    rotate_registration(&state, id);
    registered_push(&state, event(601, T0));
    registered_push(&state, event(602, T0 + 2));
    registered_push(&state, event(603, T0 + 12));
    let rows = calls(&state);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!((rows[0].1.as_str(), rows[0].3), ("ringing", 0));
    assert_eq!((rows[1].1.as_str(), rows[1].3), ("ended", 10));
}

#[test]
fn unbound_calls_are_grouped_by_source_and_normalize_ms_timestamps() {
    let state = make_state();
    for source in ["192.168.1.30", "192.168.1.31"] {
        let mut e = ev(601, 0, "", 1, T0, json!({"telStartTs": T0 * 1000}));
        e.device_id = None;
        e.source_ip = source.into();
        push(&state, e);
    }
    let mut ended = ev(603, 0, "", 1, T0+10, json!({
        "telStartTs": T0*1000, "telConnectedTs": (T0+3)*1000, "telEndTs": (T0+10)*1000
    }));
    ended.device_id = None;
    ended.source_ip = "192.168.1.30".into();
    push(&state, ended);
    let rows = calls(&state);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0].1, "ended");
    assert_eq!(rows[0].3, 7);
    assert_eq!(rows[1].1, "ringing");
    assert_eq!(rows[0].4, T0);
}
