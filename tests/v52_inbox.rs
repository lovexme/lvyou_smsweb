//! v1.2 B 路测试：502/503 关联、终态不回退、未关联可见、收件箱
//! 搜索/分页/已读、保留期清理、发短信落 sms_sent 记录。
//!
//! A 路 push/lib 接线已就绪：本文件走 crate 公开路径
//! （inbox_routes + push::PushEvent 真实结构）。handler 逻辑测试
//! 直接挂 inbox router（登录态/CSRF 由 lib 全局中间件覆盖，
//! comm 发送记录用例走真实 build_app 登录态完整路径验证）。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Method, Request, StatusCode};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::db::now_ts;
use lvyou_smsweb_rust::devices::NewDevice;
use lvyou_smsweb_rust::mock_device::{spawn_mock, MockConfig};
use lvyou_smsweb_rust::{build_app, AppState};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tower::ServiceExt;

use lvyou_smsweb_rust::inbox_routes;
use lvyou_smsweb_rust::inbox_routes::{apply_sms_push, apply_sms_push_input, SmsPushInput};
use lvyou_smsweb_rust::push::PushEvent;

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-v52";

fn make_state() -> Arc<AppState> {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-v52-test-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut map = HashMap::new();
    map.insert(
        "BMDB".to_string(),
        dir.join("data.db").to_string_lossy().to_string(),
    );
    map.insert("BMUIPASS".to_string(), UI_PASS.to_string());
    map.insert("BMDEVALLOWLOOPBACK".to_string(), "1".to_string());
    let config = Config::from_map(&map).expect("config");
    AppState::new(config).expect("state")
}

fn insert_device(state: &AppState, dev_id: &str, ip: &str, port: i64) -> i64 {
    state
        .db
        .insert_device(&NewDevice {
            dev_id: dev_id.into(),
            grp: "auto".into(),
            ip: ip.into(),
            port,
            mac: format!(
                "aa:bb:cc:dd:ee:{:02x}",
                SEQ.fetch_add(1, Ordering::SeqCst) % 200 + 1
            ),
            user: "admin".into(),
            passwd: "mock-pass".into(),
            alias: "v52-device".into(),
        })
        .expect("insert device")
}

fn exec(state: &AppState, sql: &str, params: &[&dyn rusqlite::ToSql]) {
    let conn = state.db.0.lock().unwrap();
    conn.execute(sql, params).unwrap();
}

fn query_string(state: &AppState, sql: &str, params: &[&dyn rusqlite::ToSql]) -> String {
    let conn = state.db.0.lock().unwrap();
    conn.query_row(sql, params, |r| r.get::<_, String>(0))
        .unwrap()
}

fn query_i64(state: &AppState, sql: &str, params: &[&dyn rusqlite::ToSql]) -> i64 {
    let conn = state.db.0.lock().unwrap();
    conn.query_row(sql, params, |r| r.get::<_, i64>(0)).unwrap()
}

fn seed_sent(
    state: &AppState,
    request_key: &str,
    device_id: i64,
    slot: i64,
    phone: &str,
    status: &str,
    created_ts: i64,
) {
    inbox_routes::ensure_tables(state).unwrap();
    exec(
        state,
        "INSERT INTO sms_sent(request_key,device_id,slot,phone,content,status,detail,created_ts,updated_ts,instance_id,dev_id_text)
         SELECT ?1,?2,?3,?4,'测试内容',?5,'',?6,?6,instance_id,devId FROM devices WHERE id=?2",
        &[
            &request_key,
            &device_id,
            &slot,
            &phone,
            &status,
            &created_ts,
        ],
    );
}

fn sent_status(state: &AppState, request_key: &str) -> String {
    query_string(
        state,
        "SELECT status FROM sms_sent WHERE request_key=?1",
        &[&request_key],
    )
}

fn push_input(
    state: &AppState,
    event_id: i64,
    msg_type: i64,
    device_id: Option<i64>,
    raw: Value,
) -> SmsPushInput {
    SmsPushInput {
        event_id,
        msg_type,
        device_id,
        instance_id: device_id
            .and_then(|id| state.db.get_device(id).unwrap())
            .map(|dev| dev.instance_id)
            .unwrap_or_default(),
        dev_id_text: raw
            .get("devId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        slot: raw.get("slot").and_then(|v| v.as_i64()),
        peer: raw
            .get("phNum")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        event_ts: raw.get("msgTs").and_then(|v| v.as_i64()).unwrap_or(0),
        raw,
    }
}

async fn send(
    app: &axum::Router,
    method: Method,
    uri: &str,
    body: Option<String>,
    cookie: Option<&str>,
    csrf: Option<&str>,
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        builder = builder.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        builder = builder.header("x-csrf-token", t);
    }
    let mut req = builder
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.unwrap_or_default()))
        .unwrap();
    req.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:12345".parse::<std::net::SocketAddr>().unwrap(),
    ));
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (status, headers, value)
}

fn inbox_app(state: Arc<AppState>) -> axum::Router {
    axum::Router::new()
        .merge(inbox_routes::router())
        .with_state(state)
}

#[test]
fn apply_502_then_503_delivered_and_terminal_no_regress() {
    let state = make_state();
    let dev = insert_device(&state, "dev-v52-1", "192.168.1.50", 80);
    let now = now_ts();
    seed_sent(&state, "req-a", dev, 1, "13800138000", "accepted", now - 60);

    // 502（号码带 +86 前缀，归一化后匹配）-> sent
    let ev502 = PushEvent {
        id: 101,
        msg_type: 502,
        sub_type: None,
        code: None,
        device_id: Some(dev),
        dev_id_text: "dev-v52-1".into(),
        dev_id: "dev-v52-1".into(),
        instance_id: state.db.get_device(dev).unwrap().unwrap().instance_id,
        summary: String::new(),
        slot: Some(1),
        peer: "+8613800138000".into(),
        content: "测试内容".into(),
        raw: json!({"type":502,"devId":"dev-v52-1","slot":1,"phNum":"+8613800138000",
                    "smsBd":"测试内容","msgTs":now,"smsSendMr":[171]}),
        parse_status: "ok".into(),
        source_ip: "192.168.1.50".into(),
        received_ts: now,
        event_ts: now,
    };
    apply_sms_push(&state, &ev502).unwrap();
    assert_eq!(sent_status(&state, "req-a"), "sent");
    assert_eq!(
        query_i64(
            &state,
            "SELECT last_event_id FROM sms_sent WHERE request_key='req-a'",
            &[]
        ),
        101
    );

    // 同 event 重复推送幂等
    apply_sms_push(&state, &ev502).unwrap();
    assert_eq!(sent_status(&state, "req-a"), "sent");

    // 503 smsSt=0 -> delivered
    apply_sms_push_input(
        &state,
        &push_input(
            &state,
            102,
            503,
            Some(dev),
            json!({"type":503,"devId":"dev-v52-1","slot":1,"phNum":"13800138000",
                   "msgTs":now+5,"smsSendMr":171,"smsSt":0}),
        ),
    )
    .unwrap();
    assert_eq!(sent_status(&state, "req-a"), "delivered");

    // 旧 502（新 event）不得把 delivered 回退到 sent
    apply_sms_push_input(
        &state,
        &push_input(
            &state,
            103,
            502,
            Some(dev),
            json!({"type":502,"slot":1,"phNum":"13800138000","msgTs":now+6}),
        ),
    )
    .unwrap();
    assert_eq!(sent_status(&state, "req-a"), "delivered");

    // 后续失败 503 不得把 delivered 改 failed
    apply_sms_push_input(
        &state,
        &push_input(
            &state,
            104,
            503,
            Some(dev),
            json!({"type":503,"slot":1,"phNum":"13800138000","msgTs":now+7,"smsSt":64}),
        ),
    )
    .unwrap();
    assert_eq!(sent_status(&state, "req-a"), "delivered");
}

#[test]
fn apply_request_key_priority_and_failed_terminal() {
    let state = make_state();
    let dev = insert_device(&state, "dev-v52-2", "192.168.1.51", 80);
    let now = now_ts();
    // 同设备/卡槽/号码两条：tid 精确命中较旧一条，不误关联最近一条
    seed_sent(
        &state,
        "req-old",
        dev,
        1,
        "13900139000",
        "accepted",
        now - 600,
    );
    seed_sent(
        &state,
        "req-new",
        dev,
        1,
        "13900139000",
        "accepted",
        now - 60,
    );
    apply_sms_push_input(
        &state,
        &push_input(
            &state,
            201,
            502,
            Some(dev),
            json!({"type":502,"slot":1,"phNum":"13900139000","msgTs":now,"tid":"req-old"}),
        ),
    )
    .unwrap();
    assert_eq!(sent_status(&state, "req-old"), "sent");
    assert_eq!(sent_status(&state, "req-new"), "accepted");

    // 503 临时失败 96..=127：推进到 sent，不判 failed
    apply_sms_push_input(
        &state,
        &push_input(
            &state,
            202,
            503,
            Some(dev),
            json!({"type":503,"slot":1,"phNum":"13900139000","msgTs":now+10,
                   "tid":"req-old","smsSt":100}),
        ),
    )
    .unwrap();
    assert_eq!(sent_status(&state, "req-old"), "sent");

    // 503 永久失败 -> failed；其后 502 不覆盖 failed
    apply_sms_push_input(
        &state,
        &push_input(
            &state,
            203,
            503,
            Some(dev),
            json!({"type":503,"slot":1,"phNum":"13900139000","msgTs":now+20,
                   "tid":"req-old","smsSt":64}),
        ),
    )
    .unwrap();
    assert_eq!(sent_status(&state, "req-old"), "failed");
    apply_sms_push_input(
        &state,
        &push_input(
            &state,
            204,
            502,
            Some(dev),
            json!({"type":502,"slot":1,"phNum":"13900139000","msgTs":now+30,"tid":"req-old"}),
        ),
    )
    .unwrap();
    assert_eq!(sent_status(&state, "req-old"), "failed");
    let detail = query_string(
        &state,
        "SELECT detail FROM sms_sent WHERE request_key='req-old'",
        &[],
    );
    assert!(detail.contains("终态保持"), "{detail}");

    // 501 由 A 路入 inbox，本路 no-op
    apply_sms_push_input(
        &state,
        &push_input(
            &state,
            205,
            501,
            Some(dev),
            json!({"type":501,"slot":1,"phNum":"10086","smsBd":"余额","msgTs":now}),
        ),
    )
    .unwrap();
}

#[tokio::test]
async fn unmatched_visible_and_retry_matches_later() {
    let state = make_state();
    let dev = insert_device(&state, "dev-v52-3", "192.168.1.52", 80);
    let now = now_ts();
    inbox_routes::ensure_tables(&state).unwrap();

    // 无发送记录时 502 未关联登记，不丢
    let ev = push_input(
        &state,
        301,
        502,
        Some(dev),
        json!({"type":502,"slot":2,"phNum":"13700137000","msgTs":now}),
    );
    apply_sms_push_input(&state, &ev).unwrap();

    let app = inbox_app(state.clone());
    let (status, _, v) = send(&app, Method::GET, "/api/sms/sent", None, None, None).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["unmatched_count"], 1);
    assert_eq!(v["unmatched_events"][0]["event_id"], 301);
    assert_eq!(v["unmatched_events"][0]["msg_type"], 502);

    // 发送记录后补 + 同 event 重推 -> 匹配成功，未关联清除
    seed_sent(
        &state,
        "req-late",
        dev,
        2,
        "13700137000",
        "accepted",
        now - 30,
    );
    apply_sms_push_input(&state, &ev).unwrap();
    assert_eq!(sent_status(&state, "req-late"), "sent");
    let (_, _, v) = send(&app, Method::GET, "/api/sms/sent", None, None, None).await;
    assert_eq!(v["unmatched_count"], 0);
    assert_eq!(v["items"][0]["status"], "sent");
    assert_eq!(v["items"][0]["devId"], "dev-v52-3");

    // status 过滤 + 非法 status 400
    let (_, _, v) = send(
        &app,
        Method::GET,
        "/api/sms/sent?status=sent",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(v["total"], 1);
    let (status, _, _) = send(
        &app,
        Method::GET,
        "/api/sms/sent?status=bogus",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn inbox_search_pagination_read_and_retention() {
    let state = make_state();
    let dev = insert_device(&state, "dev-v52-4", "192.168.1.53", 80);
    let now = now_ts();
    inbox_routes::ensure_tables(&state).unwrap();
    for i in 0..25 {
        exec(
            &state,
            "INSERT INTO sms_inbox(event_id,device_id,dev_id_text,slot,peer,content,received_ts,event_ts,is_read)
             VALUES(?1,?2,'dev-v52-4',1,?3,?4,?5,?5,0)",
            &[
                &(1000 + i),
                &dev,
                &format!("10086"),
                &format!("话费余额通知第{i}条"),
                &(now - i * 60),
            ],
        );
    }
    exec(
        &state,
        "INSERT INTO sms_inbox(event_id,device_id,dev_id_text,slot,peer,content,received_ts,event_ts,is_read)
         VALUES(2000,?1,'dev-v52-4',2,'95555','验证码 654321',?2,?2,0)",
        &[&dev, &now],
    );

    exec(&state, "UPDATE sms_inbox SET instance_id=(SELECT instance_id FROM devices WHERE id=?1) WHERE device_id=?1", &[&dev]);
    let app = inbox_app(state.clone());
    // 分页 + 未读数
    let (status, _, v) = send(
        &app,
        Method::GET,
        "/api/inbox?page=1&page_size=10",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["total"], 26);
    assert_eq!(v["pages"], 3);
    assert_eq!(v["unread_count"], 26);
    assert_eq!(v["items"].as_array().unwrap().len(), 10);
    assert_eq!(v["items"][0]["peer"], "95555");
    assert_eq!(v["items"][0]["devId"], "dev-v52-4");
    assert_eq!(v["items"][0]["is_read"], false);

    // 搜索内容 / 号码
    let (_, _, v) = send(
        &app,
        Method::GET,
        "/api/inbox?q=%E9%AA%8C%E8%AF%81%E7%A0%81",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(v["total"], 1);
    let (_, _, v) = send(&app, Method::GET, "/api/inbox?q=10086", None, None, None).await;
    assert_eq!(v["total"], 25);

    // 单条已读 + 不存在 404
    let first_id = query_i64(&state, "SELECT id FROM sms_inbox WHERE peer='95555'", &[]);
    let (status, _, v) = send(
        &app,
        Method::POST,
        &format!("/api/inbox/{first_id}/read"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["unread_count"], 25);
    let (status, _, _) = send(
        &app,
        Method::POST,
        "/api/inbox/999999/read",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 只看未读
    let (_, _, v) = send(&app, Method::GET, "/api/inbox?unread=1", None, None, None).await;
    assert_eq!(v["total"], 25);

    // 全部已读（按设备）
    let (status, _, v) = send(
        &app, Method::POST, "/api/inbox/read-all", Some("[]".into()), None, None,
    ).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
    let (status, _, v) = send(
        &app,
        Method::POST,
        "/api/inbox/read-all",
        Some(json!({"device_id": dev}).to_string()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["updated"], 25);
    assert_eq!(v["unread_count"], 0);

    // 保留期：超期已读删、超期未读留
    let old = now - 100 * 24 * 3600;
    exec(
        &state,
        "INSERT INTO sms_inbox(device_id,dev_id_text,slot,peer,content,received_ts,event_ts,is_read)
         VALUES(?1,'dev-v52-4',1,'10086','旧已读',?2,?2,1)",
        &[&dev, &old],
    );
    exec(
        &state,
        "INSERT INTO sms_inbox(device_id,dev_id_text,slot,peer,content,received_ts,event_ts,is_read)
         VALUES(?1,'dev-v52-4',1,'10086','旧未读',?2,?2,0)",
        &[&dev, &old],
    );
    let deleted = inbox_routes::cleanup_read_inbox(&state, 90).unwrap();
    assert!(deleted >= 1, "deleted={deleted}");
    assert_eq!(
        query_i64(
            &state,
            "SELECT COUNT(*) FROM sms_inbox WHERE content='旧已读'",
            &[]
        ),
        0
    );
    assert_eq!(
        query_i64(
            &state,
            "SELECT COUNT(*) FROM sms_inbox WHERE content='旧未读'",
            &[]
        ),
        1
    );
}

#[tokio::test]
async fn comm_send_records_sent_and_replay_no_duplicate() {
    let (addr, mock) = spawn_mock(MockConfig::default()).await;
    let state = make_state();
    let dev = insert_device(&state, "mockdev00001", "127.0.0.1", addr.port() as i64);
    let app = build_app(state.clone());

    let (status, headers, v) = send(
        &app,
        Method::POST,
        "/api/login",
        Some(json!({"username":"admin","password":UI_PASS}).to_string()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let cookie_of = |name: &str| -> String {
        headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|h| h.to_str().ok())
            .find(|h| h.starts_with(&format!("{name}=")))
            .map(|h| h.split(';').next().unwrap().to_string())
            .unwrap_or_else(|| panic!("cookie {name} missing"))
    };
    let cookie = format!(
        "{}; {}",
        cookie_of("board_mgr_auth"),
        cookie_of("board_mgr_csrf")
    );
    let csrf = cookie_of("board_mgr_csrf")
        .split('=')
        .nth(1)
        .unwrap()
        .to_string();

    let body = json!({
        "deviceId": dev, "slot": 1, "phone": "13800138000",
        "content": "验证码123456", "client_request_id": "v52-req-1"
    })
    .to_string();
    let (status, _, v) = send(
        &app,
        Method::POST,
        "/api/sms/send-direct",
        Some(body.clone()),
        Some(&cookie),
        Some(&csrf),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["status"], "accepted");
    assert_eq!(v["request_key"], "v52-req-1");
    assert_eq!(mock.sms_count(), 1);

    // sms_sent 落行：accepted、内容存库供 UI
    assert_eq!(sent_status(&state, "v52-req-1"), "accepted");
    assert_eq!(
        query_string(
            &state,
            "SELECT content FROM sms_sent WHERE request_key='v52-req-1'",
            &[]
        ),
        "验证码123456"
    );
    let original = state.db.get_device(dev).unwrap().unwrap();
    assert_eq!(
        query_string(
            &state,
            "SELECT dev_id_text FROM sms_sent WHERE request_key='v52-req-1'",
            &[]
        ),
        original.dev_id
    );
    assert_eq!(
        query_string(
            &state,
            "SELECT instance_id FROM sms_sent WHERE request_key='v52-req-1'",
            &[]
        ),
        original.instance_id
    );
    // 审计不记内容
    let audit = state.db.list_audit(20).unwrap();
    assert!(
        audit.iter().all(|a| !a.detail.contains("123456")),
        "{audit:?}"
    );

    // 幂等重放：不重复下发、不重复建行
    let (status, _, v) = send(
        &app,
        Method::POST,
        "/api/sms/send-direct",
        Some(body),
        Some(&cookie),
        Some(&csrf),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["deduplicated"], true);
    assert_eq!(mock.sms_count(), 1);
    assert_eq!(query_i64(&state, "SELECT COUNT(*) FROM sms_sent", &[]), 1);

    // 设备业务失败 -> sms_sent failed
    mock.fail_next_endpoint("sendsms");
    let (status, _, v) = send(
        &app,
        Method::POST,
        "/api/sms/send-direct",
        Some(
            json!({
                "deviceId": dev, "slot": 2, "phone": "13900139000",
                "content": "hello", "client_request_id": "v52-req-2"
            })
            .to_string(),
        ),
        Some(&cookie),
        Some(&csrf),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{v}");
    assert_eq!(v["status"], "failed");
    assert_eq!(sent_status(&state, "v52-req-2"), "failed");

    // 无 client_request_id -> 生成 request_key 落行
    let (status, _, v) = send(
        &app,
        Method::POST,
        "/api/sms/send-direct",
        Some(
            json!({
                "deviceId": dev, "slot": 1, "phone": "13700137000", "content": "hi"
            })
            .to_string(),
        ),
        Some(&cookie),
        Some(&csrf),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let gen_key = v["request_key"].as_str().unwrap().to_string();
    assert!(gen_key.starts_with("gen-"), "{gen_key}");
    assert_eq!(sent_status(&state, &gen_key), "accepted");
}

#[tokio::test]
async fn sent_history_uses_lookup_lease_and_accepts_late_receipts() {
    let state = make_state();
    let dev = insert_device(&state, "lease", "192.168.1.87", 80);
    let now = now_ts();
    for (key, status, age) in [
        ("fresh", "dispatched", 0),
        ("expired", "dispatched", 3600),
        ("uncertain", "unknown", 60),
        ("done", "delivered", 7200),
    ] {
        seed_sent(&state, key, dev, 1, "13800138000", status, now - age);
    }
    let app = inbox_app(state.clone());
    for (filter, expected, total, first) in [
        ("pending", "pending", 1, "fresh"),
        ("dispatched", "pending", 1, "fresh"),
        ("unknown", "unknown", 2, "uncertain"),
        ("unknown&page=2", "unknown", 2, "expired"),
        ("unknown&q=expired", "unknown", 1, "expired"),
        ("delivered", "delivered", 1, "done"),
    ] {
        let uri = format!("/api/sms/sent?device_id={dev}&page_size=1&status={filter}");
        let (http, _, data) = send(&app, Method::GET, &uri, None, None, None).await;
        assert_eq!(http, StatusCode::OK, "{data}");
        assert_eq!(data["total"], total, "{data}");
        assert_eq!(data["items"][0]["status"], expected, "{data}");
        assert_eq!(data["items"][0]["request_key"], first, "{data}");
        if first == "expired" {
            assert!(data["items"][0]["detail"]
                .as_str()
                .unwrap()
                .contains("避免重复"));
        }
    }
    assert_eq!(sent_status(&state, "expired"), "dispatched");
    apply_sms_push_input(
        &state,
        &push_input(
            &state,
            509,
            502,
            Some(dev),
            json!({"type":502,"tid":"expired","slot":1,"phNum":"13800138000","msgTs":now}),
        ),
    )
    .unwrap();
    assert_eq!(sent_status(&state, "expired"), "sent");
    let (_, _, data) = send(
        &app,
        Method::GET,
        "/api/sms/sent?status=unknown",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(data["total"], 1, "{data}");
}

#[tokio::test]
async fn replacement_keeps_previous_sms_separate_and_legacy_unbound() {
    let state = make_state();
    let id = insert_device(&state, "old-phone", "192.168.1.22", 80);
    let original = state.db.get_device(id).unwrap().unwrap();
    let now = now_ts();
    seed_sent(&state, "old-first", id, 1, "10086", "accepted", now);
    exec(&state, "INSERT INTO sms_inbox(device_id,dev_id_text,instance_id,peer,content,received_ts) SELECT id,devId,instance_id,'10086','before',?1 FROM devices", &[&now]);
    exec(&state, "INSERT INTO sms_sent(request_key,device_id,slot,phone,content,status,created_ts) VALUES ('old-unbound',?1,1,'10086','legacy','accepted',?2)", &[&id,&now]);
    exec(
        &state,
        "UPDATE devices SET instance_id='new',devId='new-phone'",
        &[],
    );
    assert_eq!(
        state
            .db
            .find_device_for_push("old-phone", "192.168.1.22")
            .unwrap(),
        None
    );
    assert_eq!(
        state.db.find_device_for_push("", "192.168.1.22").unwrap(),
        Some((id, "new".into()))
    );
    let app = inbox_app(state.clone());
    let (_, _, v) = send(&app, Method::GET, "/api/sms/sent", None, None, None).await;
    assert_eq!(v["total"], 2);
    assert_eq!(v["items"][0]["devId"], "");
    assert_eq!(v["items"][0]["instance_id"], "");
    assert_eq!(v["items"][1]["devId"], "old-phone");
    assert_eq!(v["items"][1]["instance_id"], original.instance_id);
    assert_eq!(v["items"][1]["current_instance"], false);
    for path in ["/api/sms/sent", "/api/inbox"] {
        let (_, _, v) = send(
            &app,
            Method::GET,
            &format!("{path}?device_id={id}"),
            None,
            None,
            None,
        )
        .await;
        assert_eq!(v["total"], 0, "{v}");
    }
    let (_, _, v) = send(
        &app,
        Method::POST,
        "/api/inbox/read-all",
        Some(json!({"device_id":id}).to_string()),
        None,
        None,
    )
    .await;
    assert_eq!(v["updated"], 0);
    let (_, _, v) = send(&app, Method::GET, "/api/inbox", None, None, None).await;
    assert_eq!(v["unread_count"], 1);
    assert_eq!(v["items"][0]["current_instance"], false);
    for (event_id, tid) in [(100, "old-first"), (101, "old-unbound"), (102, "")] {
        apply_sms_push_input(
            &state,
            &push_input(
                &state,
                event_id,
                502,
                Some(id),
                json!({"slot":1,"tid":tid,"phNum":"10086","msgTs":now}),
            ),
        )
        .unwrap();
    }
    assert_eq!(sent_status(&state, "old-first"), "accepted");
    assert_eq!(sent_status(&state, "old-unbound"), "accepted");
    seed_sent(&state, "new-first", id, 1, "10086", "accepted", now);
    apply_sms_push_input(
        &state,
        &push_input(
            &state,
            103,
            502,
            Some(id),
            json!({"slot":1,"phNum":"10086","msgTs":now}),
        ),
    )
    .unwrap();
    assert_eq!(sent_status(&state, "new-first"), "sent");
}

#[tokio::test]
async fn legacy_sms_upgrade_keeps_unbound_history_across_reopen() {
    let state = make_state();
    let dev = insert_device(&state, "new-registration", "192.168.1.55", 80);
    let config = state.config.clone();
    state
        .db
        .0
        .lock()
        .unwrap()
        .execute_batch(
            "ALTER TABLE sms_sent DROP COLUMN instance_id;
         ALTER TABLE sms_sent DROP COLUMN dev_id_text;
         ALTER TABLE sms_inbox DROP COLUMN instance_id;",
        )
        .unwrap();
    exec(&state, "INSERT INTO sms_sent(request_key,device_id,slot,phone,content,status) VALUES ('legacy',?1,1,'10086','kept','accepted')", &[&dev]);
    exec(&state, "INSERT INTO sms_inbox(device_id,dev_id_text,content) VALUES (?1,'old-registration','kept')", &[&dev]);
    drop(state);
    for _ in 0..2 {
        let app = inbox_app(AppState::new(config.clone()).unwrap());
        for (url, caption) in [("/api/inbox", "old-registration"), ("/api/sms/sent", "")] {
            let (code, _, v) = send(&app, Method::GET, url, None, None, None).await;
            assert_eq!(code, StatusCode::OK, "{v}");
            let row = &v["items"][0];
            assert_eq!(row["content"], "kept");
            assert_eq!(row["devId"], caption);
            assert_eq!(row["instance_id"], "");
            assert_eq!(row["current_instance"], false);
        }
    }
}

#[tokio::test]
async fn nullable_legacy_rows_do_not_hide_the_entire_page() {
    let state = make_state();
    exec(
        &state,
        "INSERT INTO sms_sent(request_key,device_id,slot,phone,content,status,detail,updated_ts)
        VALUES (NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL),('good',1,2,'10086','kept','sent','',2)",
        &[],
    );
    exec(
        &state,
        "INSERT INTO sms_inbox(peer,content,event_ts) VALUES(NULL,'old',NULL)",
        &[],
    );
    let app = inbox_app(state);
    let (code, _, page) = send(&app, Method::GET, "/api/sms/sent", None, None, None).await;
    assert_eq!(code, StatusCode::OK, "{page}");
    assert_eq!(page["total"], 2);
    assert_eq!(page["items"][0]["content"], "kept");
    let (code, _, unknown) = send(
        &app,
        Method::GET,
        "/api/sms/sent?status=unknown",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(unknown["total"], 1);
    let row = &unknown["items"][0];
    assert!(row["slot"].is_null() && row["device_id"].is_null());
    assert_eq!(row["status"], "unknown");
    let (code, _, inbox) = send(&app, Method::GET, "/api/inbox", None, None, None).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(inbox["items"][0]["content"], "old");
}

#[tokio::test]
async fn confirmed_read_scope_respects_search_cutoff_and_new_arrivals() {
    let state = make_state();
    inbox_routes::ensure_tables(&state).unwrap();
    let app = inbox_app(state.clone());
    let now = now_ts();
    let insert = |content: &str, ts: i64| {
        exec(&state, "INSERT INTO sms_inbox(peer,content,received_ts) VALUES ('demo',?1,?2)", &[&content, &ts]);
    };
    insert("other", now - 400 * 86400);
    insert("a%_1", now);
    insert("az1", now);
    insert("a%_2", now - 400 * 86400);
    let (_, _, page) = send(&app, Method::GET, "/api/inbox?read_scope=1&q=a%25_&page_size=1", None, None, None).await;
    let scope = &page["read_scope"];
    assert_eq!(scope["q"], "a%_");
    assert_eq!(scope["unread"], 2);
    assert_eq!(scope["expired"], 1);
    insert("a%_3", now);
    for body in [json!({}), json!({"q":"", "unread":2}), json!({"device_id":3})] {
        let (status, _, _) = send(&app, Method::POST, "/api/inbox/read-matching",
            Some(body.to_string()), None, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let (status, _, _) = send(&app, Method::POST, "/api/inbox/read-all",
        Some(scope.to_string()), None, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, result) = send(&app, Method::POST, "/api/inbox/read-matching",
        Some(scope.to_string()), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["updated"], 2);
    let (_, _, all) = send(&app, Method::GET, "/api/inbox?read_scope=1", None, None, None).await;
    assert_eq!(result["unread_count"], 3);
    assert_eq!(all["read_scope"]["unread"], 3);
    assert_eq!(all["read_scope"]["expired"], 1);
    assert_eq!(query_i64(&state, "SELECT COUNT(*) FROM sms_inbox WHERE is_read=0 AND content IN ('other','az1','a%_3')", &[]), 3);
    exec(&state, "UPDATE sms_inbox SET is_read=1 WHERE content='other'", &[]);
    let (status, _, _) = send(&app, Method::POST, "/api/inbox/read-matching",
        Some(all["read_scope"].to_string()), None, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(query_i64(&state, "SELECT COUNT(*) FROM sms_inbox WHERE is_read=0", &[]), 2);
}

#[tokio::test]
async fn simultaneous_read_confirmations_only_commit_once() {
    let state = make_state();
    inbox_routes::ensure_tables(&state).unwrap();
    let app = inbox_app(state.clone());
    exec(&state, "INSERT INTO sms_inbox(peer,content,received_ts) VALUES ('demo','one',?1)", &[&now_ts()]);
    let (_, _, page) = send(&app, Method::GET, "/api/inbox?read_scope=1", None, None, None).await;
    let body = page["read_scope"].to_string();
    let confirm = || send(&app, Method::POST, "/api/inbox/read-matching", Some(body.clone()), None, None);
    let (a, b) = tokio::join!(confirm(), confirm());
    let mut statuses = [a.0, b.0];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
    assert_eq!(query_i64(&state, "SELECT COUNT(*) FROM sms_inbox WHERE is_read=1", &[]), 1);
}
