//! v5.2.1 C 路回归：P1-9 GET 推送形态 / P1-10 501 幂等细化 /
//! P1-11 敏感字段落库脱敏 / P1-12 502/503 smsSendMr 精确关联。
//!
//! 直接挂 push+inbox+events router（登录/CSRF 由 lib 全局中间件
//! 覆盖；GET 接收端点还需 routes.rs 中间件同步豁免，见 C 路
//! 报告接线清单——本文件验证 push 模块自身契约）。
//! 样本字段按 AI 文档推送分册形态构造，未真机验证。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::db::now_ts;
use lvyou_smsweb_rust::devices::NewDevice;
use lvyou_smsweb_rust::platform::RequestAuditContext;
use lvyou_smsweb_rust::{events_routes, inbox_routes, push, AppState};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const PUSH_SECRET: &str = "v521c-push-secret-0123456789";
const PRIV: &str = "192.168.1.10:12345";
const PUB: &str = "8.8.8.8:12345";

struct Fixture {
    app: axum::Router,
    state: Arc<AppState>,
    device_id: i64,
}

fn fixture() -> Fixture {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-v521c-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut map = HashMap::new();
    map.insert(
        "BMDB".to_string(),
        dir.join("data.db").to_string_lossy().to_string(),
    );
    map.insert("BMUIPASS".to_string(), "Str0ng!pass-v521c".to_string());
    map.insert("BMDEVALLOWLOOPBACK".to_string(), "1".to_string());
    map.insert("BMPUSHSECRET".to_string(), PUSH_SECRET.to_string());
    let config = Config::from_map(&map).expect("config");
    let state = AppState::new(config).expect("state");
    let device_id = state
        .db
        .insert_device(&NewDevice {
            dev_id: "mockdev521c".into(),
            grp: "auto".into(),
            ip: "192.168.1.10".into(),
            port: 80,
            mac: format!("aa:bb:cc:dd:ee:{:02x}", (n % 200 + 1) as u8),
            user: "admin".into(),
            passwd: "mock-pass".into(),
            alias: "v521c-device".into(),
        })
        .expect("insert device");
    let app = axum::Router::new()
        .merge(push::router())
        .merge(inbox_routes::router())
        .merge(events_routes::router())
        .layer(axum::Extension(RequestAuditContext {
            username: "admin".to_string(),
            client_ip: "192.168.1.10".to_string(),
        }))
        .with_state(state.clone());
    Fixture {
        app,
        state,
        device_id,
    }
}

async fn send(
    app: &axum::Router,
    method: Method,
    uri: &str,
    body: Option<String>,
    peer: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, Value, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let mut req = builder
        .body(Body::from(body.unwrap_or_default()))
        .expect("request");
    req.extensions_mut()
        .insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
    let resp = app.clone().oneshot(req).await.expect("oneshot");
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&bytes).to_string();
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, value, text)
}

impl Fixture {
    fn query_i64(&self, sql: &str) -> i64 {
        let conn = self.state.db.0.lock().unwrap();
        conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap()
    }
    fn query_string(&self, sql: &str) -> String {
        let conn = self.state.db.0.lock().unwrap();
        conn.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap()
    }
    fn inbox_count(&self) -> i64 {
        self.query_i64("SELECT COUNT(*) FROM sms_inbox")
    }
    fn seed_sent(&self, key: &str, slot: i64, phone: &str, status: &str, created_ts: i64) {
        inbox_routes::ensure_tables(&self.state).unwrap();
        let conn = self.state.db.0.lock().unwrap();
        conn.execute(
            "INSERT INTO sms_sent(request_key,device_id,slot,phone,content,status,detail,created_ts,updated_ts,instance_id,dev_id_text)
             SELECT ?1,?2,?3,?4,'测试内容',?5,'',?6,?6,instance_id,devId FROM devices WHERE id=?2",
            rusqlite::params![key, self.device_id, slot, phone, status, created_ts],
        )
        .unwrap();
    }
    fn sent_status(&self, key: &str) -> String {
        self.query_string(&format!(
            "SELECT status FROM sms_sent WHERE request_key='{key}'"
        ))
    }
    async fn push_json(&self, payload: Value) -> (StatusCode, Value, String) {
        send(
            &self.app,
            Method::POST,
            "/api/push/device",
            Some(payload.to_string()),
            PRIV,
            &[
                ("content-type", "application/json"),
                ("x-push-secret", PUSH_SECRET),
            ],
        )
        .await
    }
}

fn sms501(peer: &str, slot: i64, sms_ts: i64, md5: &str, body: &str) -> Value {
    json!({
        "devId": "mockdev521c", "type": 501, "msgTs": sms_ts + 1,
        "slot": slot, "phNum": peer, "smsBd": body, "charset": "utf8",
        "smsTs": sms_ts, "smsMD5": md5
    })
}

// ---------- P1-9 GET 形态 ----------

#[tokio::test]
async fn get_form_and_p_json_501_into_inbox() {
    let fx = fixture();
    let now = now_ts();
    // GET+FORM：路径密钥 + query 直参（设备配置 URL 形态）
    let uri = format!(
        "/api/push/{PUSH_SECRET}?devId=mockdev521c&type=501&msgTs={}&slot=1&phNum=10086&smsBd=%E4%BD%99%E9%A2%9D%E6%8F%90%E9%86%92&charset=utf8&smsTs={now}&smsMD5=AAAA000000000001",
        now + 1
    );
    let (status, v, raw) = send(&fx.app, Method::GET, &uri, None, PRIV, &[]).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    assert_eq!(v["duplicate"], false);
    assert_eq!(fx.inbox_count(), 1);
    assert_eq!(
        fx.query_string("SELECT content FROM sms_inbox ORDER BY id DESC LIMIT 1"),
        "余额提醒"
    );

    // GET+JSON：p=整包 JSON（URL 编码），query 密钥形态
    let payload = sms501("95588", 2, now, "AAAA000000000002", "账单已出").to_string();
    let encoded: String = payload
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    let uri = format!("/api/push/device?secret={PUSH_SECRET}&p={encoded}");
    let (status, v, raw) = send(&fx.app, Method::GET, &uri, None, PRIV, &[]).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["duplicate"], false);
    assert_eq!(fx.inbox_count(), 2);
    // query 密钥绝不落 raw
    let raw_json = fx.query_string("SELECT raw_json FROM push_events ORDER BY id DESC LIMIT 1");
    assert!(!raw_json.contains(PUSH_SECRET), "{raw_json}");
    assert!(!raw_json.contains("\"secret\""), "{raw_json}");
}

#[tokio::test]
async fn get_without_secret_rejected_and_public_rejected() {
    let fx = fixture();
    let now = now_ts();
    let q = format!(
        "devId=mockdev521c&type=501&slot=1&phNum=10086&smsBd=hi&smsTs={now}&smsMD5=BBBB000000000001"
    );
    // 无密钥 GET -> 401，不入箱
    let (status, _, _) = send(
        &fx.app,
        Method::GET,
        &format!("/api/push/device?{q}"),
        None,
        PRIV,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // 错密钥路径 -> 401
    let (status, _, _) = send(
        &fx.app,
        Method::GET,
        &format!("/api/push/wrong-secret?{q}"),
        None,
        PRIV,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // 公网来源 + 正确密钥 -> 403
    let (status, _, _) = send(
        &fx.app,
        Method::GET,
        &format!("/api/push/{PUSH_SECRET}?{q}"),
        None,
        PUB,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(fx.inbox_count(), 0);
}

// ---------- P1-10 501 幂等细化 ----------

#[tokio::test]
async fn dedupe_501_peer_slot_time_and_repush() {
    let fx = fixture();
    let now = now_ts();
    let md5 = "CCCC000000000001";
    // 首条
    let (_, v, _) = fx
        .push_json(sms501("10086", 1, now, md5, "余额100元"))
        .await;
    assert_eq!(v["duplicate"], false);
    // 真正重推（字段全同）-> duplicate，不重复入箱
    let (_, v, _) = fx
        .push_json(sms501("10086", 1, now, md5, "余额100元"))
        .await;
    assert_eq!(v["duplicate"], true);
    assert_eq!(fx.inbox_count(), 1);
    // 同 MD5 异号码 -> 新短信不吞
    let (_, v, _) = fx
        .push_json(sms501("95588", 1, now, md5, "余额100元"))
        .await;
    assert_eq!(v["duplicate"], false, "异号码被吞");
    // 同 MD5 异卡槽 -> 新短信不吞
    let (_, v, _) = fx
        .push_json(sms501("10086", 2, now, md5, "余额100元"))
        .await;
    assert_eq!(v["duplicate"], false, "异卡槽被吞");
    // 同 MD5 不同时间 -> 新短信不吞
    let (_, v, _) = fx
        .push_json(sms501("10086", 1, now + 3600, md5, "余额100元"))
        .await;
    assert_eq!(v["duplicate"], false, "不同时间被吞");
    assert_eq!(fx.inbox_count(), 4);
}

// ---------- P1-11 敏感落库脱敏 ----------

#[tokio::test]
async fn sensitive_fields_masked_in_db_and_api_body_kept() {
    let fx = fixture();
    let now = now_ts();
    let mut payload = sms501("10086", 1, now, "DDDD000000000001", "您的验证码是654321");
    payload["imsi"] = json!("46007337111234");
    payload["iccId"] = json!("898607D3161990212345");
    payload["msIsdn"] = json!("+8613800001234");
    payload["smsVCode"] = json!("654321");
    let (status, _, raw) = fx.push_json(payload).await;
    assert_eq!(status, StatusCode::OK, "{raw}");

    // 402 val 内嵌 JSON 含敏感字段
    let (status, _, raw) = fx
        .push_json(json!({
            "devId": "mockdev521c", "type": 402, "subType": 46, "code": 0,
            "msgTs": now,
            "val": "{\"imsi\":\"46007337111234\",\"iccId\":\"898607D3161990212345\",\"msIsdn\":\"13800001234\",\"smsVCode\":\"654321\"}",
            "note": "sim1_imsi=46007337111234"
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");

    // DB：push_events raw_json 无明文（正文中的验证码数字除外，
    // 那是短信正文本身）；smsVCode 字段打码
    let conn = fx.state.db.0.lock().unwrap();
    let mut stmt = conn.prepare("SELECT raw_json FROM push_events").unwrap();
    let rows: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    drop(stmt);
    drop(conn);
    assert_eq!(rows.len(), 2);
    for raw_json in &rows {
        for plain in [
            "46007337111234",
            "898607D3161990212345",
            "8613800001234",
            "13800001234",
        ] {
            assert!(!raw_json.contains(plain), "{plain} 明文落库: {raw_json}");
        }
        assert!(
            !raw_json.contains("\"smsVCode\":\"654321\"")
                && !raw_json.contains("\\\"smsVCode\\\":\\\"654321\\\""),
            "smsVCode 明文落库: {raw_json}"
        );
    }
    // 收件箱正文未被误打码
    assert_eq!(
        fx.query_string("SELECT content FROM sms_inbox LIMIT 1"),
        "您的验证码是654321"
    );

    // 事件 API raw=1 回显同口径无明文
    let (status, v, raw) = send(
        &fx.app,
        Method::GET,
        "/api/events?raw=1&page_size=50",
        None,
        PRIV,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    for plain in ["46007337111234", "898607D3161990212345", "13800001234"] {
        assert!(!raw.contains(plain), "events API 回明文 {plain}: {raw}");
    }
    assert!(v["items"]
        .as_array()
        .map(|a| !a.is_empty())
        .unwrap_or(false));

    // 收件箱 API：正文在、敏感字段不在
    let (status, _, raw) = send(&fx.app, Method::GET, "/api/inbox", None, PRIV, &[]).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert!(raw.contains("您的验证码是654321"), "{raw}");
    assert!(!raw.contains("46007337111234"), "{raw}");
}

// ---------- P1-12 502/503 精确关联 ----------

#[tokio::test]
async fn mr_exact_match_same_number_two_sends() {
    let fx = fixture();
    let now = now_ts();
    // 同号码连发两条（均未终态）
    fx.seed_sent("req-first", 1, "13800138000", "accepted", now - 120);
    fx.seed_sent("req-second", 1, "13800138000", "accepted", now - 60);

    // 502 带 tid 命中第一条并落 mr=171
    let (status, _, raw) = fx
        .push_json(json!({
            "devId": "mockdev521c", "type": 502, "slot": 1,
            "phNum": "13800138000", "smsBd": "第一条", "msgTs": now,
            "tid": "req-first", "smsSendMr": [171]
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(fx.sent_status("req-first"), "sent");
    assert_eq!(fx.sent_status("req-second"), "accepted");
    assert_eq!(
        fx.query_i64("SELECT COUNT(*) FROM sms_sent_mr WHERE mr=171"),
        1
    );

    // 503 无 tid、mr=171 -> 只记到第一条，第二条不动
    let (status, _, raw) = fx
        .push_json(json!({
            "devId": "mockdev521c", "type": 503, "slot": 1,
            "phNum": "13800138000", "msgTs": now + 5,
            "smsSendMr": 171, "smsSt": 0
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(fx.sent_status("req-first"), "delivered");
    assert_eq!(fx.sent_status("req-second"), "accepted");
}

#[tokio::test]
async fn fuzzy_multi_candidate_uncertain_not_recorded() {
    let fx = fixture();
    let now = now_ts();
    fx.seed_sent("req-a", 1, "13900139000", "accepted", now - 120);
    fx.seed_sent("req-b", 1, "13900139000", "accepted", now - 60);

    // 503 无 tid 无 mr、同号码两候选 -> 不确定，两条都不记
    let (status, _, raw) = fx
        .push_json(json!({
            "devId": "mockdev521c", "type": 503, "slot": 1,
            "phNum": "13900139000", "msgTs": now, "smsSt": 0
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(fx.sent_status("req-a"), "accepted");
    assert_eq!(fx.sent_status("req-b"), "accepted");
    // 未关联登记可见且 detail 标不确定
    let detail = fx.query_string(
        "SELECT detail FROM sms_push_links WHERE sent_id IS NULL ORDER BY event_id DESC LIMIT 1",
    );
    assert!(detail.contains("不确定"), "{detail}");
    let (status, v, raw) = send(&fx.app, Method::GET, "/api/sms/sent", None, PRIV, &[]).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["unmatched_count"], 1);
}

#[tokio::test]
async fn ack402_val_mr_captured_for_503() {
    let fx = fixture();
    let now = now_ts();
    fx.seed_sent("req-ack", 1, "13700137000", "accepted", now - 60);
    fx.seed_sent("req-other", 1, "13700137000", "accepted", now - 30);

    // 402 sendsms val=172（502 未启用场景），tid 精确捕获
    let (status, _, raw) = fx
        .push_json(json!({
            "devId": "mockdev521c", "type": 402, "subType": 16, "code": 0,
            "msgTs": now, "tid": "req-ack", "val": "172", "note": ""
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(
        fx.query_i64("SELECT COUNT(*) FROM sms_sent_mr WHERE mr=172"),
        1
    );

    // 503 mr=172 -> 只记 req-ack
    let (status, _, raw) = fx
        .push_json(json!({
            "devId": "mockdev521c", "type": 503, "slot": 1,
            "phNum": "13700137000", "msgTs": now + 5,
            "smsSendMr": 172, "smsSt": 0
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(fx.sent_status("req-ack"), "delivered");
    assert_eq!(fx.sent_status("req-other"), "accepted");
}

#[tokio::test]
async fn inbox_transaction_failure_retry_and_legacy_repair() {
    let fx = fixture();
    let p = sms501("10086", 1, now_ts(), "atomic-key", "回归");
    let exec = |sql: &str| fx.state.db.0.lock().unwrap().execute_batch(sql).unwrap();
    exec(
        "CREATE TRIGGER simulate BEFORE INSERT ON sms_inbox
          BEGIN SELECT RAISE(ABORT,'simulated'); END;",
    );
    assert_eq!(
        fx.push_json(p.clone()).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(fx.query_i64("SELECT COUNT(*) FROM push_events"), 0);
    assert_eq!(fx.inbox_count(), 0);
    exec("DROP TRIGGER simulate;");
    let (status, v, _) = fx.push_json(p.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["duplicate"], false);
    assert_eq!(fx.inbox_count(), 1);
    exec("DELETE FROM sms_inbox;");
    let (_, v, _) = fx.push_json(p.clone()).await;
    assert_eq!(v["duplicate"], true);
    assert_eq!(fx.inbox_count(), 1);
    assert_eq!(fx.query_string("SELECT content FROM sms_inbox"), "回归");
    exec("UPDATE sms_inbox SET is_read=1");
    assert_eq!(fx.push_json(p).await.0, StatusCode::OK);
    assert_eq!(fx.query_i64("SELECT SUM(is_read) FROM sms_inbox"), 1);
    assert_eq!(fx.inbox_count(), 1);
}

#[tokio::test]
async fn inbox_replay_after_read_cleanup_stays_expired() {
    let fx = fixture();
    let p = sms501("10086", 1, now_ts(), "retention-key", "已过期");
    assert_eq!(fx.push_json(p.clone()).await.0, StatusCode::OK);
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute_batch(
            "UPDATE sms_inbox SET is_read=1,received_ts=1; UPDATE push_events SET received_ts=1;",
        )
        .unwrap();
    let days = fx.state.config.push_retention_days;
    assert!(days > 0);
    assert_eq!(
        inbox_routes::cleanup_read_inbox(&fx.state, days).unwrap(),
        1
    );
    assert_eq!(fx.push_json(p.clone()).await.1["duplicate"], true);
    assert_eq!(fx.inbox_count(), 0);
    fx.state.db.cleanup_push_events(days, now_ts()).unwrap();
    assert_eq!(fx.query_i64("SELECT COUNT(*) FROM push_events"), 0);
    assert_eq!(fx.push_json(p).await.1["duplicate"], true);
    assert_eq!(fx.inbox_count(), 0);
}

#[tokio::test]
async fn multipart_delivery_and_delayed_mr_reuse() {
    let fx = fixture();
    let now = now_ts();
    fx.seed_sent("first", 1, "12345", "accepted", now - 1600);
    let ack = |tid: &str, ts: i64, mr: Value| {
        json!({
            "type":502,"devId":"mockdev521c","slot":1,"phNum":"12345",
            "msgTs":ts,"tid":tid,"smsSendMr":mr
        })
    };
    let receipt = |mr: i64, st: i64, ts: i64| {
        json!({
            "type":503,"devId":"mockdev521c","slot":1,"phNum":"12345",
            "msgTs":ts,"smsSendMr":mr,"smsSt":st
        })
    };
    fx.push_json(ack("first", now - 1590, json!([255, 0])))
        .await;
    fx.push_json(receipt(0, 0, now - 1300)).await;
    assert_eq!(fx.sent_status("first"), "sent");
    fx.push_json(receipt(255, 96, now - 1250)).await;
    assert_eq!(fx.sent_status("first"), "sent");
    fx.push_json(receipt(255, 65, now - 1200)).await;
    assert_eq!(fx.sent_status("first"), "failed");
    let (_, v, _) = send(&fx.app, Method::GET, "/api/sms/sent", None, PRIV, &[]).await;
    assert_eq!(
        v["items"][0]["parts"],
        json!([
            {"mr":255,"status":"failed","smsSt":65},
            {"mr":0,"status":"delivered","smsSt":0}
        ])
    );
    fx.seed_sent("second", 1, "12345", "accepted", now - 20);
    fx.push_json(ack("second", now - 10, json!([255]))).await;
    fx.push_json(receipt(255, 0, now - 1100)).await;
    assert_eq!(fx.sent_status("first"), "delivered");
    assert_eq!(fx.sent_status("second"), "sent");
    // 乱序旧事件和无法区分两次发送的 MR 均不应改变状态。
    fx.push_json(receipt(255, 64, now - 1150)).await;
    assert_eq!(fx.sent_status("first"), "delivered");
    fx.push_json(receipt(255, 0, now)).await;
    assert_eq!(fx.sent_status("second"), "sent");
    assert_eq!(
        fx.query_i64("SELECT count(*) FROM sms_push_links WHERE sent_id IS NULL"),
        1
    );
}

#[tokio::test]
async fn review_receipt_before_ack_reconciles() {
    let fx = fixture();
    let now = now_ts();
    fx.seed_sent("first", 1, "12345", "accepted", now - 1600);
    let ack = |tid: &str, ts: i64, mr: Value| {
        json!({
            "type":502,"devId":"mockdev521c","slot":1,"phNum":"12345",
            "msgTs":ts,"tid":tid,"smsSendMr":mr
        })
    };
    let receipt = |mr: i64, st: i64, ts: i64| {
        json!({
            "type":503,"devId":"mockdev521c","slot":1,"phNum":"12345",
            "msgTs":ts,"smsSendMr":mr,"smsSt":st
        })
    };

    fx.push_json(receipt(171, 0, now - 100)).await;
    fx.push_json(ack("first", now - 130, json!([171, 172])))
        .await;
    fx.push_json(receipt(172, 0, now - 99)).await;
    assert_eq!(fx.sent_status("first"), "delivered");
    assert_eq!(
        fx.query_i64("SELECT count(*) FROM sms_push_links WHERE sent_id IS NULL"),
        0
    );
    fx.push_json(receipt(171, 0, now - 100)).await;
    assert_eq!(fx.sent_status("first"), "delivered");
}

#[tokio::test]
async fn review_distinct_parts_same_tid_second() {
    let fx = fixture();
    let now = now_ts();
    fx.seed_sent("first", 1, "12345", "accepted", now - 1600);
    let ack = |tid: &str, ts: i64, mr: Value| {
        json!({
            "type":502,"devId":"mockdev521c","slot":1,"phNum":"12345",
            "msgTs":ts,"tid":tid,"smsSendMr":mr
        })
    };
    let receipt = |mr: i64, st: i64, ts: i64| {
        json!({
            "type":503,"devId":"mockdev521c","slot":1,"phNum":"12345",
            "msgTs":ts,"smsSendMr":mr,"smsSt":st
        })
    };

    fx.push_json(ack("first", now - 130, json!([171, 172])))
        .await;
    for mr in [171, 172] {
        let mut v = receipt(mr, 0, now - 100);
        v["tid"] = json!("first");
        fx.push_json(v).await;
    }
    assert_eq!(fx.sent_status("first"), "delivered");
}

#[tokio::test]
async fn review_late_old_receipt_cannot_deliver_new_sms() {
    let fx = fixture();
    let now = now_ts();
    fx.seed_sent("first", 1, "12345", "accepted", now - 93600);
    let ack = |tid: &str, ts: i64, mr: Value| {
        json!({
            "type":502,"devId":"mockdev521c","slot":1,"phNum":"12345",
            "msgTs":ts,"tid":tid,"smsSendMr":mr
        })
    };
    let receipt = |mr: i64, st: i64, ts: i64| {
        json!({
            "type":503,"devId":"mockdev521c","slot":1,"phNum":"12345",
            "msgTs":ts,"smsSendMr":mr,"smsSt":st
        })
    };

    fx.push_json(ack("first", now - 93590, json!([172]))).await;
    fx.seed_sent("second", 1, "12345", "accepted", now - 3600);
    fx.push_json(ack("second", now - 3590, json!([172]))).await;
    let mut v = receipt(172, 0, now);
    v["smsScts"] = json!(now - 93590);
    v["smsDt"] = json!(now - 90000);
    fx.push_json(v).await;
    assert_eq!(fx.sent_status("first"), "delivered");
    assert_eq!(fx.sent_status("second"), "sent");
}

#[tokio::test]
async fn fuzzy_lookup_finds_ambiguity_beyond_first_hundred() {
    let fx = fixture();
    let now = now_ts();
    fx.seed_sent("early", 1, "12345", "accepted", now - 120);
    for n in 0..99 {
        fx.seed_sent(
            &format!("unrelated-{n}"),
            1,
            "67890",
            "accepted",
            now - 110 + n,
        );
    }
    fx.seed_sent("latest", 1, "12345", "accepted", now - 2);
    let (s,_,_)=fx.push_json(json!({"type":502,"devId":"mockdev521c","slot":1,"phNum":"12345","msgTs":now,"smsSendMr":171})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(fx.sent_status("latest"), "accepted");
    assert_eq!(
        fx.query_i64("SELECT count(*) FROM sms_push_links WHERE sent_id IS NULL"),
        1
    );
}

#[tokio::test]
async fn replacement_cannot_replay_old_receipt_into_reused_mr() {
    let fx = fixture();
    let now = now_ts();
    let receipt = json!({"type":503,"devId":"mockdev521c","slot":1,"phNum":"10086","msgTs":now,"smsSendMr":17,"smsSt":0});
    assert_eq!(fx.push_json(receipt).await.0, StatusCode::OK);
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute(
            "UPDATE devices SET instance_id='new-instance',devId='replacement'",
            [],
        )
        .unwrap();
    fx.seed_sent("new-ack", 1, "10086", "accepted", now);
    let ack = json!({"type":502,"devId":"replacement","slot":1,"phNum":"10086","msgTs":now,"smsSendMr":[17],"tid":"new-ack"});
    assert_eq!(fx.push_json(ack).await.0, StatusCode::OK);
    assert_eq!(fx.sent_status("new-ack"), "sent");
    assert_eq!(
        fx.query_i64("SELECT COUNT(*) FROM sms_push_links WHERE sent_id IS NULL"),
        1
    );
    let new_receipt = json!({"type":503,"devId":"replacement","slot":1,"phNum":"10086","msgTs":now+1,"smsSendMr":17,"smsSt":0});
    assert_eq!(fx.push_json(new_receipt).await.0, StatusCode::OK);
    assert_eq!(fx.sent_status("new-ack"), "delivered");
}


#[tokio::test]
async fn exact_sms_key_rejects_wrong_peer_or_slot_and_keeps_delivered_parts() {
    let fx = fixture();
    let now = now_ts();
    fx.seed_sent("bound", 1, "12345", "accepted", now - 100);
    for (slot, peer) in [(2, "12345"), (1, "54321")] {
        fx.push_json(json!({"type":502,"devId":"mockdev521c","slot":slot,
            "phNum":peer,"msgTs":now-90,"tid":"bound","smsSendMr":[37]})).await;
        assert_eq!(fx.sent_status("bound"), "accepted");
    }
    fx.push_json(json!({"type":502,"devId":"mockdev521c","slot":1,
        "phNum":"12345","msgTs":now-80,"tid":"bound","smsSendMr":[37]})).await;
    assert_eq!(fx.sent_status("bound"), "sent");
    fx.push_json(json!({"type":503,"devId":"mockdev521c","slot":1,
        "phNum":"12345","msgTs":now-70,"smsDt":(now-70)*1000,"tid":"bound","smsSendMr":37,"smsSt":0})).await;
    assert_eq!(fx.sent_status("bound"), "delivered");
    fx.push_json(json!({"type":503,"devId":"mockdev521c","slot":1,
        "phNum":"12345","msgTs":now-60,"tid":"bound","smsSendMr":37,"smsSt":96})).await;
    assert_eq!(fx.sent_status("bound"), "delivered");
    assert_eq!(fx.query_i64("SELECT sms_st FROM sms_part_receipts"),0);
}
