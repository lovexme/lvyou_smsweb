//! v1.2 A路推送接收核心回归：鉴权拒绝/禁用404/公网拒绝/
//! 幂等501/解析失败落库/998心跳touch不写事件/未知设备落库/
//! 路径secret/status不泄密/641按键打码/旧库schema v3升级。
//! 样本字段为静态推断，未真机验证。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Method, Request, StatusCode};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::db::Db;
use lvyou_smsweb_rust::devices::NewDevice;
use lvyou_smsweb_rust::push::source_allowed;
use lvyou_smsweb_rust::{build_app, AppState};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-v52push";
const PUSH_SECRET: &str = "push-secret-at-least-32-chars-long!!";

fn temp_dir(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-v52push-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Fixture {
    app: axum::Router,
    state: std::sync::Arc<AppState>,
    device_id: i64,
    cookie: String,
}

fn base_map(dir: &PathBuf, push_secret: Option<&str>) -> HashMap<String, String> {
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
    // 测试来源用私网 IP 注入 ConnectInfo；loopback 放行开着
    // 也不影响私网判定用例（公网用例单独注入公网 IP）。
    map.insert("BMDEVALLOWLOOPBACK".to_string(), "1".to_string());
    if let Some(s) = push_secret {
        map.insert("BMPUSHSECRET".to_string(), s.to_string());
    }
    map
}

async fn fixture(push_secret: Option<&str>) -> Fixture {
    let dir = temp_dir("fx");
    let config = Config::from_map(&base_map(&dir, push_secret)).expect("config");
    let state = AppState::new(config).expect("state");
    let device_id = state
        .db
        .insert_device(&NewDevice {
            dev_id: "mockdev00001".into(),
            grp: "auto".into(),
            ip: "192.168.1.10".into(),
            port: 80,
            mac: "aa:bb:cc:dd:ee:ff".into(),
            user: "admin".into(),
            passwd: "mock-pass".into(),
            alias: "mock-device".into(),
        })
        .expect("insert device");
    let app = build_app(state.clone());
    let (status, headers, resp) = send(
        &app,
        req(
            Method::POST,
            "/api/login",
            Some(serde_json::json!({"username":"admin","password":UI_PASS}).to_string()),
            "192.168.1.10:12345",
            &[("content-type", "application/json")],
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "login {resp}");
    let cookie = headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|c| c.starts_with("board_mgr_auth="))
        .map(|c| c.split(';').next().unwrap().to_string())
        .expect("auth cookie");
    Fixture {
        app,
        state,
        device_id,
        cookie,
    }
}

fn req(
    method: Method,
    uri: &str,
    body: Option<String>,
    peer: &str,
    headers: &[(&str, &str)],
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let mut request = builder
        .body(Body::from(body.unwrap_or_default()))
        .expect("request");
    request
        .extensions_mut()
        .insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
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

impl Fixture {
    async fn push(
        &self,
        uri: &str,
        body: &str,
        peer: &str,
        secret_header: Option<&str>,
    ) -> (StatusCode, serde_json::Value, String) {
        let mut headers = vec![("content-type", "application/json")];
        if let Some(s) = secret_header {
            headers.push(("x-push-secret", s));
        }
        let (status, _, raw) = send(
            &self.app,
            req(Method::POST, uri, Some(body.to_string()), peer, &headers),
        )
        .await;
        let v = serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null);
        (status, v, raw)
    }

    fn counts(&self) -> (i64, i64, i64) {
        self.state.db.push_status_counts().expect("counts")
    }
}

#[tokio::test]
async fn disabled_when_no_secret_404() {
    let fx = fixture(None).await;
    let (status, _, _) = fx
        .push(
            "/api/push/device",
            r#"{"type":501,"devId":"mockdev00001"}"#,
            "192.168.1.10:12345",
            Some("anything"),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // status 登录态可见 enabled=false 且不含 secret
    let (status, _, raw) = send(
        &fx.app,
        req(
            Method::GET,
            "/api/push/status",
            None,
            "192.168.1.10:12345",
            &[("cookie", &fx.cookie)],
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["enabled"], false);
    assert_eq!(v["secret_configured"], false);
    // v5.4.2：默认窗口由 300 调为 2700（45 分钟），配合 40 分钟探活间隔。
    assert_eq!(v["heartbeat_window_secs"], 2700);
    assert_eq!(v["retention_days"], 90);
}

#[tokio::test]
async fn auth_reject_and_public_source_reject() {
    let fx = fixture(Some(PUSH_SECRET)).await;
    // 密钥错 401
    let (status, _, _) = fx
        .push(
            "/api/push/device",
            r#"{"type":998,"devId":"mockdev00001"}"#,
            "192.168.1.10:12345",
            Some("wrong-secret"),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // 无密钥 401
    let (status, _, _) = fx
        .push(
            "/api/push/device",
            r#"{"type":998,"devId":"mockdev00001"}"#,
            "192.168.1.10:12345",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // 公网来源即使密钥对也 403
    let (status, _, _) = fx
        .push(
            "/api/push/device",
            r#"{"type":998,"devId":"mockdev00001"}"#,
            "8.8.8.8:12345",
            Some(PUSH_SECRET),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // 纯函数口径
    assert!(!source_allowed("8.8.8.8".parse().unwrap(), true));
    assert!(source_allowed("192.168.1.10".parse().unwrap(), false));
    assert!(!source_allowed("127.0.0.1".parse().unwrap(), false));
    // Bearer 形态可过（998 心跳 200）
    let (status, _, raw) = send(
        &fx.app,
        req(
            Method::POST,
            "/api/push/device",
            Some(r#"{"type":998,"devId":"mockdev00001"}"#.to_string()),
            "192.168.1.10:12345",
            &[
                ("content-type", "application/json"),
                ("authorization", &format!("Bearer {PUSH_SECRET}")),
            ],
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    // 路径 secret 形态可过，错路径 401
    let (status, v, _) = fx
        .push(
            &format!("/api/push/{PUSH_SECRET}"),
            r#"{"type":100,"devId":"mockdev00001"}"#,
            "192.168.1.10:12345",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["ok"], true);
    let (status, _, _) = fx
        .push(
            "/api/push/not-the-secret",
            r#"{"type":100,"devId":"mockdev00001"}"#,
            "192.168.1.10:12345",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn sms_501_idempotent_and_inbox() {
    let fx = fixture(Some(PUSH_SECRET)).await;
    let body = r#"{"type":501,"devId":"mockdev00001","slot":1,"phNum":"13800000000","smsBd":"验证码 123456","smsMD5":"abc123md5","msgTs":1700000000,"token":"leak-me-not"}"#;
    let (status, v, raw) = fx
        .push(
            "/api/push/device",
            body,
            "192.168.1.10:12345",
            Some(PUSH_SECRET),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["duplicate"], false);
    let event_id = v["event_id"].as_i64().expect("event_id");
    // 重投同 smsMD5：duplicate 且同 event_id，不重复入箱
    let (status, v, _) = fx
        .push(
            "/api/push/device",
            body,
            "192.168.1.10:12345",
            Some(PUSH_SECRET),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["duplicate"], true);
    assert_eq!(v["event_id"].as_i64(), Some(event_id));
    let (events, unread, last) = fx.counts();
    assert_eq!(events, 1);
    assert_eq!(unread, 1);
    assert!(last > 0);
    // raw 脱敏：token 不落明文
    let conn = fx.state.db.0.lock().unwrap();
    let raw_json: String = conn
        .query_row(
            "SELECT raw_json FROM push_events WHERE id=?1",
            [event_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!raw_json.contains("leak-me-not"), "{raw_json}");
    let (dev, peer, content): (Option<i64>, String, String) = conn
        .query_row(
            "SELECT device_id,peer,content FROM sms_inbox WHERE event_id=?1",
            [event_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(dev, Some(fx.device_id));
    assert_eq!(peer, "13800000000");
    assert!(content.contains("123456"));
}

#[tokio::test]
async fn unparsed_stored_still_200_and_empty_400() {
    let fx = fixture(Some(PUSH_SECRET)).await;
    let (status, v, raw) = fx
        .push(
            "/api/push/device",
            "this is not json {{{ token=leak-me-not",
            "192.168.1.10:12345",
            Some(PUSH_SECRET),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    let event_id = v["event_id"].as_i64().expect("event_id");
    let conn = fx.state.db.0.lock().unwrap();
    let (parse_status, raw_json): (String, String) = conn
        .query_row(
            "SELECT parse_status,raw_json FROM push_events WHERE id=?1",
            [event_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(parse_status, "unparsed");
    assert!(!raw_json.contains("leak-me-not"), "{raw_json}");
    drop(conn);
    // 完全空体 400
    let (status, _, _) = fx
        .push(
            "/api/push/device",
            "",
            "192.168.1.10:12345",
            Some(PUSH_SECRET),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // form 兜底可解析
    let (status, v, _) = fx
        .push(
            "/api/push/device",
            "type=204&devId=mockdev00001&slot=2",
            "192.168.1.10:12345",
            Some(PUSH_SECRET),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["ok"], true);
}

#[tokio::test]
async fn heartbeat_touch_no_event_noise() {
    let fx = fixture(Some(PUSH_SECRET)).await;
    for t in [998, 100] {
        let (status, v, _) = fx
            .push(
                "/api/push/device",
                &format!(r#"{{"type":{t},"devId":"mockdev00001"}}"#),
                "192.168.1.10:12345",
                Some(PUSH_SECRET),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(v["duplicate"], false);
        assert!(v.get("event_id").is_none(), "心跳不写事件: {v}");
    }
    let (events, _, _) = fx.counts();
    assert_eq!(events, 0, "998/100 不写 push_events");
    let dev = fx.state.db.get_device(fx.device_id).unwrap().unwrap();
    assert!(dev.last_seen > 0);
    assert_eq!(dev.last_seen_source, "heartbeat");
    assert!(dev.last_heartbeat_ts > 0);
    let api = dev.to_api_json(dev.last_seen);
    assert_eq!(api["status"], "online");
    assert_eq!(api["lastSeenSource"], "heartbeat");
    assert_eq!(api["lastHeartbeatTs"], dev.last_heartbeat_ts);
    // 探活 touch 标 probe（旧签名兼容）
    fx.state
        .db
        .touch_last_seen(fx.device_id, dev.last_seen + 10)
        .unwrap();
    let dev = fx.state.db.get_device(fx.device_id).unwrap().unwrap();
    assert_eq!(dev.last_seen_source, "probe");
    assert!(dev.last_heartbeat_ts > 0, "probe 不清心跳时间");
}

#[tokio::test]
async fn unknown_device_still_stored() {
    let fx = fixture(Some(PUSH_SECRET)).await;
    // devId 未登记 + 来源 IP 未登记：仍落库 device_id NULL
    let (status, v, _) = fx
        .push(
            "/api/push/device",
            r#"{"type":501,"devId":"unknown-dev","slot":1,"phNum":"13700000000","smsBd":"hi","smsMD5":"md5-unknown"}"#,
            "192.168.9.9:12345",
            Some(PUSH_SECRET),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let event_id = v["event_id"].as_i64().expect("event_id");
    let conn = fx.state.db.0.lock().unwrap();
    let (dev, dev_text): (Option<i64>, String) = conn
        .query_row(
            "SELECT device_id,dev_id_text FROM push_events WHERE id=?1",
            [event_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(dev, None);
    assert_eq!(dev_text, "unknown-dev");
    drop(conn);
    // 仅 IP 命中（无 devId）也能识别
    let (status, v, _) = fx
        .push(
            "/api/push/device",
            r#"{"type":204,"slot":1,"tid":"tid-ip-match"}"#,
            "192.168.1.10:12345",
            Some(PUSH_SECRET),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let event_id = v["event_id"].as_i64().expect("event_id");
    let conn = fx.state.db.0.lock().unwrap();
    let dev: Option<i64> = conn
        .query_row(
            "SELECT device_id FROM push_events WHERE id=?1",
            [event_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(dev, Some(fx.device_id));
}

#[tokio::test]
async fn status_no_secret_and_requires_login() {
    let fx = fixture(Some(PUSH_SECRET)).await;
    // 未登录 401
    let (status, _, _) = send(
        &fx.app,
        req(
            Method::GET,
            "/api/push/status",
            None,
            "192.168.1.10:12345",
            &[],
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, raw) = send(
        &fx.app,
        req(
            Method::GET,
            "/api/push/status",
            None,
            "192.168.1.10:12345",
            &[("cookie", &fx.cookie)],
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert!(!raw.contains(PUSH_SECRET), "status 不得含 secret 明文");
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["enabled"], true);
    assert_eq!(v["endpoint"], "/api/push/device");
    assert_eq!(v["path_endpoint_template"], "/api/push/{secret}");
}

#[tokio::test]
async fn keypress_641_redacted() {
    let fx = fixture(Some(PUSH_SECRET)).await;
    let (status, v, _) = fx
        .push(
            "/api/push/device",
            r#"{"type":641,"devId":"mockdev00001","slot":1,"phNum":"13900000000","key":"5","dtmf":"9","digits":"1234","tid":"tid-641"}"#,
            "192.168.1.10:12345",
            Some(PUSH_SECRET),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let event_id = v["event_id"].as_i64().expect("event_id");
    let conn = fx.state.db.0.lock().unwrap();
    let raw_json: String = conn
        .query_row(
            "SELECT raw_json FROM push_events WHERE id=?1",
            [event_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!raw_json.contains("\"5\""), "{raw_json}");
    assert!(!raw_json.contains("1234"), "{raw_json}");
}

#[test]
fn config_push_fields_and_validation() {
    let dir = temp_dir("cfg");
    let mut map = base_map(&dir, Some(PUSH_SECRET));
    map.insert("BMHEARTBEATWINDOWSECS".into(), "120".into());
    map.insert("BMPUSHRETENTIONDAYS".into(), "0".into());
    let cfg = Config::from_map(&map).expect("config");
    assert_eq!(cfg.heartbeat_window_secs, 120);
    assert_eq!(cfg.push_retention_days, 0);
    let dbg = format!("{cfg:?}");
    assert!(!dbg.contains(PUSH_SECRET), "Debug 脱敏: {dbg}");
    map.insert("BMHEARTBEATWINDOWSECS".into(), "0".into());
    assert!(Config::from_map(&map).is_err(), "心跳窗口必须正整数");
    map.insert("BMHEARTBEATWINDOWSECS".into(), "300".into());
    map.insert("BMPUSHRETENTIONDAYS".into(), "-1".into());
    assert!(Config::from_map(&map).is_err(), "保留天数不得为负");
}

#[test]
fn legacy_db_upgrades_to_schema_v4() {
    let dir = temp_dir("legacy");
    let path = dir.join("data.db");
    {
        // 原版旧 schema（无 v3 列/四表）
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE devices (
                 id INTEGER PRIMARY KEY, devId VARCHAR(128) UNIQUE,
                 grp VARCHAR(64) DEFAULT 'auto', ip VARCHAR(45) NOT NULL UNIQUE,
                 mac VARCHAR(32) UNIQUE, user VARCHAR(64) DEFAULT '',
                 passwd VARCHAR(64) DEFAULT '', status VARCHAR(32) DEFAULT 'unknown',
                 lastSeen BIGINT DEFAULT 0, sim1number VARCHAR(32) DEFAULT '',
                 sim1operator VARCHAR(64) DEFAULT '', sim1signal INTEGER DEFAULT 0,
                 sim2number VARCHAR(32) DEFAULT '', sim2operator VARCHAR(64) DEFAULT '',
                 sim2signal INTEGER DEFAULT 0, token TEXT DEFAULT '',
                 firmware_version VARCHAR(64) DEFAULT '', alias VARCHAR(128) DEFAULT '',
                 created VARCHAR(32) DEFAULT '');
             INSERT INTO devices(devId,ip) VALUES('legacydev','192.168.1.20');",
        )
        .unwrap();
    }
    for _ in 0..2 {
        // 重复打开幂等
        let db = Db::open(&path).expect("open legacy");
        let (items, total, _, _) = db
            .list_devices(1, 10, "", "", lvyou_smsweb_rust::db::now_ts())
            .unwrap();
        assert_eq!(total, 1);
        assert_eq!(items[0].last_seen_source, "");
        assert_eq!(items[0].last_heartbeat_ts, 0);
        let conn = db.0.lock().unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 4);
        for table in ["push_events", "sms_inbox", "sms_sent", "call_records"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "{table} 应存在");
        }
    }
}

#[tokio::test]
async fn failed_call_projection_rolls_back_event_and_retry_projects_once() {
    let fx = fixture(Some(PUSH_SECRET)).await;
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER transient_call_projection BEFORE INSERT ON call_records
         BEGIN SELECT RAISE(ABORT, 'synthetic storage failure'); END;",
        )
        .unwrap();
    let body = r#"{"type":601,"devId":"mockdev00001","phNum":"5550101","slot":1}"#;
    let send_call = || {
        fx.push(
            "/api/push/device",
            body,
            "192.168.1.10:12345",
            Some(PUSH_SECRET),
        )
    };
    assert_eq!(send_call().await.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(fx.counts().0, 0);
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER transient_call_projection;")
        .unwrap();
    assert_eq!(send_call().await.0, StatusCode::OK);
    assert_eq!(send_call().await.0, StatusCode::OK);
    assert_eq!(fx.counts().0, 1);
    let count: i64 = fx
        .state
        .db
        .0
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM call_records", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn failed_sms_receipt_projection_rolls_back_event_and_retry_projects_once() {
    let fx = fixture(Some(PUSH_SECRET)).await;
    lvyou_smsweb_rust::inbox_routes::ensure_tables(&fx.state).unwrap();
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER transient_receipt_projection BEFORE INSERT ON sms_push_links
         BEGIN SELECT RAISE(ABORT, 'synthetic storage failure'); END;",
        )
        .unwrap();
    let body = r#"{"type":503,"devId":"mockdev00001","phNum":"5550101","slot":1,"smsSt":0,"smsSendMr":11}"#;
    let send_receipt = || {
        fx.push(
            "/api/push/device",
            body,
            "192.168.1.10:12345",
            Some(PUSH_SECRET),
        )
    };
    assert_eq!(send_receipt().await.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(fx.counts().0, 0);
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER transient_receipt_projection;")
        .unwrap();
    assert_eq!(send_receipt().await.0, StatusCode::OK);
    assert_eq!(send_receipt().await.0, StatusCode::OK);
    assert_eq!(fx.counts().0, 1);
    let count: i64 = fx
        .state
        .db
        .0
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM sms_push_links", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn sms_projection_propagates_ledger_read_errors_not_missing_rows() {
    let fx = fixture(Some(PUSH_SECRET)).await;
    lvyou_smsweb_rust::inbox_routes::ensure_tables(&fx.state).unwrap();
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO sms_sent(request_key,device_id,slot,status)
         VALUES('synthetic-ledger',?1,1,CAST('bad storage type' AS BLOB))",
            [fx.device_id],
        )
        .unwrap();
    let body = r#"{"type":503,"devId":"mockdev00001","slot":1,"tid":"synthetic-ledger","smsSt":0}"#;
    let resend = || {
        fx.push(
            "/api/push/device",
            body,
            "192.168.1.10:12345",
            Some(PUSH_SECRET),
        )
    };
    assert_eq!(resend().await.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(fx.counts().0, 0);
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute(
            "DELETE FROM sms_sent WHERE request_key='synthetic-ledger'",
            [],
        )
        .unwrap();
    assert_eq!(resend().await.0, StatusCode::OK);
    assert_eq!(fx.counts().0, 1);
}

#[tokio::test]
async fn same_sms_from_two_sources_does_not_collapse_and_legacy_retries_stay_idempotent() {
    let fx = fixture(Some(PUSH_SECRET)).await;
    let body = r#"{"type":501,"slot":1,"phNum":"10086","smsBd":"notice","smsTs":1700000020}"#;
    for (ip, duplicate) in [
        ("192.168.1.21:12345", false),
        ("192.168.1.21:12346", true),
        ("192.168.1.22:12345", false),
        ("192.168.1.22:12346", true),
    ] {
        let (http, v, raw) = fx
            .push("/api/push/device", body, ip, Some(PUSH_SECRET))
            .await;
        assert_eq!(http, StatusCode::OK, "{raw}");
        assert_eq!(v["duplicate"], duplicate, "{raw}");
        if ip == "192.168.1.21:12345" {
            fx.state.db.0.lock().unwrap().execute(
                "UPDATE push_events SET dedupe_key=substr(dedupe_key,1,instr(dedupe_key,'|')-1)",[]).unwrap();
        }
    }
    assert_eq!(fx.counts().1, 2);
}

#[tokio::test]
async fn replacement_push_is_not_a_retry_of_the_old_instance() {
    let fx = fixture(Some(PUSH_SECRET)).await;
    let body = r#"{"type":501,"devId":"mockdev00001","slot":1,"phNum":"10086","smsBd":"notice","smsTs":1700000030}"#;
    for i in 0..3 {
        if i == 1 {
            fx.state
                .db
                .0
                .lock()
                .unwrap()
                .execute("UPDATE devices SET instance_id='replacement'", [])
                .unwrap();
        }
        let (http, v, raw) = fx
            .push(
                "/api/push/device",
                body,
                "192.168.1.10:12345",
                Some(PUSH_SECRET),
            )
            .await;
        assert_eq!(http, StatusCode::OK, "{raw}");
        assert_eq!(v["duplicate"], i == 2, "{raw}");
    }
    assert_eq!(fx.counts().1, 2);
}

fn prior_501_key(dev_id: &str, scope: &str) -> String {
    use sha2::{Digest,Sha256};
    let content=format!("{:x}",Sha256::digest(b"notice"));
    let base=format!("501:{:x}",Sha256::digest(format!("{dev_id}||10086|1|t1700000020|{content}").as_bytes()));
    format!("{base}|{:x}",Sha256::digest(scope.as_bytes()))
}

#[tokio::test]
async fn legacy_push_keys_same_instance_survive_dhcp_and_exact_replay() {
    let fx = fixture(Some(PUSH_SECRET)).await;
    let body=r#"{"type":501,"slot":1,"phNum":"10086","smsBd":"notice","smsTs":1700000020}"#;
    let source="192.168.1.10";
    let inst=fx.state.db.get_device(fx.device_id).unwrap().unwrap().instance_id;
    assert_eq!(fx.push("/api/push/device",body,"192.168.1.10:12345",Some(PUSH_SECRET)).await.1["duplicate"],false);
    // Reproduce ca99705's actual source-prefixed hash, including instance suffix.
    let previous=prior_501_key(&format!("source:{source}:0:"),&format!("instance:{inst}"));
    fx.state.db.lock_conn().execute("UPDATE push_events SET dedupe_key=?1",[previous]).unwrap();
    fx.state.db.lock_conn().execute("UPDATE devices SET ip='192.168.1.11' WHERE id=?1",[fx.device_id]).unwrap();
    for _ in 0..2 {
        let (s,v,raw)=fx.push("/api/push/device",body,"192.168.1.11:12345",Some(PUSH_SECRET)).await;
        assert_eq!(s,StatusCode::OK,"{raw}");
        assert_eq!(v["duplicate"],true,"{raw}");
    }
    // Older a12aad1 canonical base also remains compatible.
    let original=prior_501_key("",&format!("instance:{inst}"));
    fx.state.db.lock_conn().execute("UPDATE push_events SET dedupe_key=?1",[original]).unwrap();
    assert_eq!(fx.push("/api/push/device",body,"192.168.1.11:12345",Some(PUSH_SECRET)).await.1["duplicate"],true);
    assert_eq!(fx.counts().1,1);
}

#[tokio::test]
async fn legacy_unknown_push_keys_replay_only_from_original_source() {
    let fx=fixture(Some(PUSH_SECRET)).await;
    let body=r#"{"type":501,"devId":"unregistered","slot":1,"phNum":"10086","smsBd":"notice","smsTs":1700000020}"#;
    assert_eq!(fx.push("/api/push/device",body,"192.168.9.9:12345",Some(PUSH_SECRET)).await.1["duplicate"],false);
    let old=prior_501_key("unregistered","device:unregistered");
    fx.state.db.lock_conn().execute("UPDATE push_events SET dedupe_key=?1",[old]).unwrap();
    assert_eq!(fx.push("/api/push/device",body,"192.168.9.9:12346",Some(PUSH_SECRET)).await.1["duplicate"],true);
    assert_eq!(fx.push("/api/push/device",body,"192.168.9.10:12345",Some(PUSH_SECRET)).await.1["duplicate"],false);
    assert_eq!(fx.push("/api/push/device",body,"192.168.9.10:12346",Some(PUSH_SECRET)).await.1["duplicate"],true);
    assert_eq!(fx.counts().1,2);
}

#[tokio::test]
async fn known_instance_tombstone_prevents_replay_after_retention() {
    let fx=fixture(Some(PUSH_SECRET)).await;
    let body=r#"{"type":501,"slot":1,"phNum":"10086","smsBd":"notice","smsTs":1700000020}"#;
    let inst=fx.state.db.get_device(fx.device_id).unwrap().unwrap().instance_id;
    let key=prior_501_key("source:192.168.1.10:0:",&format!("instance:{inst}"));
    // Tombstone from immediately prior version retains scope and source hash.
    fx.state.db.lock_conn().execute("INSERT INTO expired_sms_keys(dedupe_key,event_id,expires_ts) VALUES(?1,777,?2)",
        rusqlite::params![key,lvyou_smsweb_rust::db::now_ts()+3600]).unwrap();
    let (s,v,raw)=fx.push("/api/push/device",body,"192.168.1.10:12345",Some(PUSH_SECRET)).await;
    assert_eq!(s,StatusCode::OK,"{raw}");
    assert_eq!(v["duplicate"],true,"{raw}");
    assert_eq!(v["event_id"],777);
    fx.state.db.lock_conn().execute("UPDATE devices SET ip='192.168.1.11' WHERE id=?1",[fx.device_id]).unwrap();
    let (_,v,raw)=fx.push("/api/push/device",body,"192.168.1.11:12345",Some(PUSH_SECRET)).await;
    assert_eq!(v["duplicate"],true,"{raw}");
    assert_eq!(v["event_id"],777);
    assert_eq!(fx.counts().1,0);
}
