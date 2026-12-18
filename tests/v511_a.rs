//! v5.1.1 A 路回归（复核 01/05/06 + 数据库逐版本迁移）：
//! - instance_id 不可复用：删除重登记必新值、重扫同行不变、
//!   硬件身份冲突轮换、预览身份核对函数（B 路接线面）；
//! - 旧 schema 迁移：原版 19 列样本 + 更早缺 signal/firmware
//!   样本，重复迁移两次数据保留、新列默认值合理；
//! - 双槽 NOSIM：stat 解析落库、号码 API sim_status/available
//!   标记、历史号码保留，POWOFF 与 NOSIM 区分；
//! - 详情字段：mock stat（mockwifi/信号 80/X31v126/PLMN 46011）
//!   详情可读 current_wifi/signal/model/firmware/plmn/operator，
//!   stat 失败时降级 DB 值 + stat_error。
//! 全部 mock 假设，未真机验证。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Method, Request, StatusCode};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::db::Db;
use lvyou_smsweb_rust::devices::{
    decode_ssid, parse_stat_update, sim_availability, split_hw_ver, NewDevice, StatUpdate,
};
use lvyou_smsweb_rust::mock_device::{spawn_mock, MockConfig, MockHandle};
use lvyou_smsweb_rust::{build_app, AppState};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-v511a";

fn temp_dir(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-v511a-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Fixture {
    app: axum::Router,
    state: std::sync::Arc<AppState>,
    mock: MockHandle,
    mock_port: u16,
    device_id: i64,
    cookie: String,
    csrf: String,
}

async fn fixture() -> Fixture {
    let (addr, mock) = spawn_mock(MockConfig::default()).await;
    let dir = temp_dir("fx");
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
    let body = serde_json::json!({"username": "admin", "password": UI_PASS}).to_string();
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
        mock,
        mock_port: addr.port(),
        device_id,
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

    async fn delete(&self, uri: &str) -> (StatusCode, serde_json::Value, String) {
        let (status, _, raw) = send(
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
        let v = serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null);
        (status, v, raw)
    }

    async fn scan_and_wait(&self, payload: serde_json::Value) -> serde_json::Value {
        let (status, v, raw) = self.post("/api/scan/start", payload).await;
        assert_eq!(status, StatusCode::OK, "scan start: {raw}");
        let scan_id = v["scanId"].as_str().expect("scanId").to_string();
        for _ in 0..200 {
            let (status, v, raw) = self.get(&format!("/api/scan/status/{scan_id}")).await;
            assert_eq!(status, StatusCode::OK, "scan status: {raw}");
            if !matches!(v["status"].as_str(), Some("running" | "saving")) {
                return v;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("scan {scan_id} did not finish in time");
    }
}

// ---------- 01 instance_id ----------

#[test]
fn instance_id_not_reused_after_delete_and_reregister() {
    let dir = temp_dir("inst");
    let db = Db::open(&dir.join("data.db")).unwrap();
    let mk = |dev_id: &str, mac: &str| NewDevice {
        dev_id: dev_id.into(),
        ip: "192.168.1.50".into(),
        mac: mac.into(),
        user: "admin".into(),
        passwd: "mock-pass".into(),
        ..Default::default()
    };
    let id_a = db.insert_device(&mk("devA", "aa:aa:aa:aa:aa:aa")).unwrap();
    let a = db.get_device(id_a).unwrap().unwrap();
    assert!(!a.instance_id.is_empty(), "新登记必须有 instance_id");
    // 身份核对：正确组合通过，硬件标识冲突/空 instance 拒绝
    assert!(db
        .verify_device_identity(
            id_a,
            &a.instance_id,
            Some("devA"),
            Some("AA:AA:AA:AA:AA:AA"),
            Some("192.168.1.50")
        )
        .unwrap());
    assert!(!db
        .verify_device_identity(id_a, &a.instance_id, Some("devB"), None, None)
        .unwrap());
    assert!(!db
        .verify_device_identity(id_a, "", None, None, None)
        .unwrap());
    let ident = db.get_device_identity(id_a).unwrap().unwrap();
    assert_eq!(ident.instance_id, a.instance_id);
    assert_eq!(ident.dev_id, "devA");

    // 删除后同 IP 重新登记（整数 id 可能复用）：instance_id 必须不同，
    // 旧预览身份核对必须失败（复核 01 核心验收的后端地基）。
    {
        let conn = db.0.lock().unwrap();
        conn.execute("DELETE FROM devices WHERE id=?1", [id_a])
            .unwrap();
    }
    let id_b = db.insert_device(&mk("devB", "bb:bb:bb:bb:bb:bb")).unwrap();
    let b = db.get_device(id_b).unwrap().unwrap();
    assert_ne!(
        b.instance_id, a.instance_id,
        "删除重登记不得复用 instance_id"
    );
    assert!(
        !db.verify_device_identity(id_b, &a.instance_id, Some("devA"), None, None)
            .unwrap(),
        "旧预览身份不得匹配替换后的设备"
    );
    assert!(db
        .verify_device_identity(id_b, &b.instance_id, Some("devB"), None, None)
        .unwrap());
    // stat 回写不改变 instance_id
    db.update_device_stat(
        id_b,
        &StatUpdate {
            sim1number: Some("13800000001".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        db.get_device(id_b).unwrap().unwrap().instance_id,
        b.instance_id
    );
}

#[tokio::test]
async fn rescan_same_device_keeps_instance_hardware_conflict_rotates() {
    let fx = fixture().await;
    let before = fx.state.db.get_device(fx.device_id).unwrap().unwrap();
    assert!(!before.instance_id.is_empty());
    // 设备列表 API 暴露 instance_id
    let (status, v, raw) = fx.get("/api/devices").await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["items"][0]["instance_id"], before.instance_id.as_str());
    assert_eq!(v["items"][0]["instanceId"], before.instance_id.as_str());

    // 同一设备重扫：同一行、instance_id 不变
    let st = fx
        .scan_and_wait(serde_json::json!({
            "cidr": "127.0.0.1/32",
            "port": fx.mock_port,
            "user": "admin",
            "password": "mock-pass",
        }))
        .await;
    assert_eq!(st["status"], "done", "{st}");
    assert_eq!(st["devices"][0]["id"], fx.device_id);
    let after = fx.state.db.get_device(fx.device_id).unwrap().unwrap();
    assert_eq!(
        after.instance_id, before.instance_id,
        "重扫同机 instance_id 不变"
    );

    // 硬件替换：删行后以另一 devId 占同 IP 登记，再扫到真机——
    // 旧行被另一硬件沿用，instance_id 必须轮换使旧预览失效。
    let (status, _, raw) = fx
        .delete(&format!(
            "/api/devices/{}?expected_instance_id={}",
            fx.device_id, after.instance_id
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let squatter_id = fx
        .state
        .db
        .insert_device(&NewDevice {
            dev_id: "otherdev999".into(),
            ip: "127.0.0.1".into(),
            port: fx.mock_port as i64,
            user: "admin".into(),
            passwd: "mock-pass".into(),
            ..Default::default()
        })
        .unwrap();
    let squatter = fx.state.db.get_device(squatter_id).unwrap().unwrap();
    let st = fx
        .scan_and_wait(serde_json::json!({
            "cidr": "127.0.0.1/32",
            "port": fx.mock_port,
            "user": "admin",
            "password": "mock-pass",
        }))
        .await;
    assert_eq!(st["status"], "done", "{st}");
    let rotated = fx.state.db.get_device(squatter_id).unwrap().unwrap();
    assert_eq!(rotated.dev_id, "mockdev00001");
    assert_ne!(
        rotated.instance_id, squatter.instance_id,
        "硬件身份冲突时 instance_id 必须轮换"
    );
}

// ---------- 兼容/迁移 ----------

/// 用当前 Db 建文件后替换 devices 表为旧 schema 样本并清版本标记，
/// 模拟存量旧库；随后两次 Db::open 验证迁移幂等。
fn legacy_db(tag: &str, ddl_and_seed: &str) -> PathBuf {
    let dir = temp_dir(tag);
    let path = dir.join("data.db");
    {
        let db = Db::open(&path).unwrap();
        let conn = db.0.lock().unwrap();
        conn.execute_batch(&format!(
            "DROP INDEX IF EXISTS idx_devices_instance_id;
             DROP TABLE devices;
             {ddl_and_seed}
             PRAGMA user_version=0;"
        ))
        .unwrap();
    }
    path
}

fn assert_migrated(path: &PathBuf, expect_numbers: (&str, &str)) -> Vec<String> {
    let mut instances = Vec::new();
    for round in 0..2 {
        let db = Db::open(path).unwrap();
        {
            let conn = db.0.lock().unwrap();
            let version: i64 = conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(
                version, 4,
                "round {round} user_version 应为 4（v5.2.1 schema v4）"
            );
        }
        let (items, total, _, _) = db
            .list_devices(1, 500, "", "", lvyou_smsweb_rust::db::now_ts())
            .unwrap();
        assert_eq!(total, 2, "round {round} 数据行数保留");
        let mut round_instances: Vec<String> =
            items.iter().map(|d| d.instance_id.clone()).collect();
        round_instances.sort();
        assert!(
            round_instances.iter().all(|i| !i.is_empty()),
            "存量行 instance_id 补齐: {round_instances:?}"
        );
        assert_ne!(
            round_instances[0], round_instances[1],
            "存量行 instance_id 互不相同"
        );
        if round == 0 {
            instances = round_instances.clone();
            // 原值保留 + 新列默认值
            let d = items
                .iter()
                .find(|d| d.ip == "192.168.1.10")
                .expect("seed row");
            assert_eq!(d.port, 80, "port 默认 80");
            assert_eq!(d.sim1number, expect_numbers.0);
            assert_eq!(d.sim2number, expect_numbers.1);
            assert_eq!(d.sim1_status, "");
            assert_eq!(d.sim1_plmn, "");
            assert_eq!(d.model, "");
            assert_eq!(d.current_wifi, "");
            assert_eq!(d.wifi_signal, 0);
            // 迁移后 stat 回写新列可用
            db.update_device_stat(
                d.id,
                &StatUpdate {
                    sim1_status: Some("NOSIM".into()),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(db.get_device(d.id).unwrap().unwrap().sim1_status, "NOSIM");
        } else {
            assert_eq!(
                round_instances, instances,
                "重复迁移不得更换已有 instance_id"
            );
        }
    }
    instances
}

#[test]
fn migration_original_19col_schema_twice() {
    // 原版 19 列（无 port/instance_id/状态列）
    let path = legacy_db(
        "mig19",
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
         INSERT INTO devices(devId,ip,mac,user,passwd,sim1number,sim2number,firmware_version)
             VALUES('devA','192.168.1.10','aa:aa:aa:aa:aa:aa','admin','x','13800000001','13800000002','X31v126');
         INSERT INTO devices(devId,ip,user,passwd) VALUES('devB','192.168.1.11','admin','x');",
    );
    assert_migrated(&path, ("13800000001", "13800000002"));
    // 存量未拆 firmware 在 API 层现场拆分展示
    let db = Db::open(&path).unwrap();
    let (items, _, _, _) = db.list_devices(1, 500, "", "", 0).unwrap();
    let d = items.iter().find(|d| d.ip == "192.168.1.10").unwrap();
    let v = d.to_api_json(0);
    assert_eq!(v["model"], "X31");
    assert_eq!(v["firmware"], "v126");
}

#[test]
fn migration_earlier_schema_missing_signal_firmware_twice() {
    // 更早版：缺 sim 信号/固件/token/alias/created/port 等多列
    let path = legacy_db(
        "migearly",
        "CREATE TABLE devices (
             id INTEGER PRIMARY KEY, devId VARCHAR(128) UNIQUE,
             grp VARCHAR(64) DEFAULT 'auto', ip VARCHAR(45) NOT NULL UNIQUE,
             mac VARCHAR(32) UNIQUE, user VARCHAR(64) DEFAULT '',
             passwd VARCHAR(64) DEFAULT '', status VARCHAR(32) DEFAULT 'unknown',
             lastSeen BIGINT DEFAULT 0, sim1number VARCHAR(32) DEFAULT '',
             sim1operator VARCHAR(64) DEFAULT '',
             sim2number VARCHAR(32) DEFAULT '', sim2operator VARCHAR(64) DEFAULT '');
         INSERT INTO devices(devId,ip,sim1number,sim2number)
             VALUES('devA','192.168.1.10','13800000001','13800000002');
         INSERT INTO devices(ip) VALUES('192.168.1.11');",
    );
    assert_migrated(&path, ("13800000001", "13800000002"));
    let db = Db::open(&path).unwrap();
    let (items, _, _, _) = db.list_devices(1, 500, "", "", 0).unwrap();
    let d = items.iter().find(|d| d.ip == "192.168.1.10").unwrap();
    assert_eq!(d.sim1signal, 0, "补齐的信号列默认 0");
    assert_eq!(d.firmware_version, "", "补齐的固件列默认空");
}

// ---------- 05 双槽无卡 ----------

#[tokio::test]
async fn nosim_numbers_marked_unavailable_history_kept() {
    let fx = fixture().await;
    // 先 stat 一次：双槽 OK、号码落库、在线
    let (status, v, raw) = fx.get(&format!("/api/devices/{}/stat", fx.device_id)).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["parsed"]["sim1_status"], "OK");
    let (status, v, raw) = fx.get("/api/numbers").await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["total"], 2);
    for item in v["items"].as_array().unwrap() {
        assert_eq!(item["sim_status"], "ok", "{item}");
        assert_eq!(item["available"], true, "{item}");
        assert!(!item["instance_id"].as_str().unwrap().is_empty());
        assert_eq!(item["plmn"], "46011");
    }

    // 双槽拔卡：stat 返回 NOSIM 且不带卡详情
    fx.mock.set_sim_status(1, "NOSIM");
    fx.mock.set_sim_status(2, "NOSIM");
    let (status, v, raw) = fx.get(&format!("/api/devices/{}/stat", fx.device_id)).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["parsed"]["sim1_status"], "NOSIM");
    assert_eq!(v["parsed"]["sim2_status"], "NOSIM");

    // 历史号码保留两条，但 sim_status=nosim、available=false
    let (status, v, raw) = fx.get("/api/numbers").await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["total"], 2, "历史号码保留: {raw}");
    let numbers: Vec<&str> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["number"].as_str().unwrap())
        .collect();
    assert!(numbers.contains(&"13800000001") && numbers.contains(&"13800000002"));
    for item in v["items"].as_array().unwrap() {
        assert_eq!(item["sim_status"], "nosim", "{item}");
        assert_eq!(item["slot_status"], "NOSIM", "{item}");
        assert_eq!(item["available"], false, "NOSIM 不得作发送候选: {item}");
    }

    // 区分关机：slot1 POWOFF -> offline，slot2 仍 nosim
    fx.mock.set_sim_status(1, "POWOFF");
    let (status, _, raw) = fx.get(&format!("/api/devices/{}/stat", fx.device_id)).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let (_, v, _) = fx.get("/api/numbers").await;
    let by_slot = |slot: i64| {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["slot"] == slot)
            .unwrap()
            .clone()
    };
    assert_eq!(by_slot(1)["sim_status"], "offline");
    assert_eq!(by_slot(1)["available"], false);
    assert_eq!(by_slot(2)["sim_status"], "nosim");
    assert_eq!(by_slot(2)["available"], false);
}

// ---------- 06 详情字段 ----------

#[tokio::test]
async fn detail_fields_from_mock_stat_and_db_fallback() {
    let fx = fixture().await;
    let (status, v, raw) = fx
        .get(&format!("/api/devices/{}/detail", fx.device_id))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["stat_source"], "live", "{raw}");
    let d = &v["device"];
    assert_eq!(d["current_wifi"], "mockwifi", "{raw}");
    assert_eq!(d["currentWifi"], "mockwifi");
    assert_eq!(d["wifiName"], "mockwifi");
    assert_eq!(d["signal"], 80, "{raw}");
    assert_eq!(d["wifi_signal"], 80);
    assert_eq!(d["model"], "X31", "hwVer 拆型号: {raw}");
    assert_eq!(d["firmware"], "v126", "hwVer 拆固件: {raw}");
    assert_eq!(d["firmwareVersion"], "v126");
    assert_eq!(d["hwVer"], "X31v126");
    assert_eq!(d["plmn"], "46011", "{raw}");
    assert_eq!(d["operator"], "中国电信", "PLMN 46011 映射: {raw}");
    assert!(!d["instance_id"].as_str().unwrap().is_empty());
    assert_eq!(d["sims"]["sim1"]["plmn"], "46011");
    assert_eq!(d["sims"]["sim1"]["sim_status"], "ok");
    assert_eq!(d["sims"]["sim1"]["available"], true);
    // stat 回写落库
    let row = fx.state.db.get_device(fx.device_id).unwrap().unwrap();
    assert_eq!(row.current_wifi, "mockwifi");
    assert_eq!(row.model, "X31");
    assert_eq!(row.firmware_version, "v126");
    assert_eq!(row.sim1_plmn, "46011");
    assert_eq!(row.sim1_status, "OK");

    // stat 失败：详情不拖垮，降级 DB 值 + stat_error 区分
    *fx.mock.fail_next_cmd.lock().unwrap() = Some("stat".to_string());
    let (status, v, raw) = fx
        .get(&format!("/api/devices/{}/detail", fx.device_id))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["stat_source"], "db", "{raw}");
    assert!(
        v["stat_error"]
            .as_str()
            .map(|e| !e.is_empty())
            .unwrap_or(false),
        "{raw}"
    );
    assert_eq!(v["device"]["current_wifi"], "mockwifi", "DB 存量值: {raw}");
    assert_eq!(v["device"]["model"], "X31");
}

// ---------- 解析单测 ----------

#[test]
fn parse_stat_nosim_encoded_ssid_unknown_plmn() {
    let upd = parse_stat_update(&serde_json::json!({
        "hwVer": "X31v126",
        "wifi": {"mode": "ON", "ssid": "my%20wifi%E4%B8%AD%E6%96%87", "dbm": 80},
        "slotInfo": {
            "slot1_sta": "NOSIM", "slot2_sta": "OK",
            "sim2_dbm": "66", "sim2_plmn": "99999", "sim2_msIsdn": "13800000002"
        }
    }));
    assert_eq!(upd.model.as_deref(), Some("X31"));
    assert_eq!(upd.firmware_version.as_deref(), Some("v126"));
    assert_eq!(upd.current_wifi.as_deref(), Some("my wifi中文"));
    assert_eq!(upd.wifi_signal, Some(80));
    assert_eq!(upd.sim1_status.as_deref(), Some("NOSIM"));
    assert_eq!(upd.sim1number, None, "NOSIM 无号码字段不清空历史");
    assert_eq!(upd.sim2_plmn.as_deref(), Some("99999"));
    assert_eq!(upd.sim2operator, None, "无 PLMN 映射 operator 可空");
    assert_eq!(upd.sim2signal, Some(66));

    // 未连接：wifi.ssid 空串是显式 Some("")，回写清空
    let upd = parse_stat_update(&serde_json::json!({
        "wifi": {"mode": "ON", "ssid": "", "ip": "0.0.0.0", "dbm": 0},
        "slotInfo": {"slot1_sta": "POWOFF", "slot2_sta": "NS"}
    }));
    assert_eq!(upd.current_wifi.as_deref(), Some(""));
    assert_eq!(upd.wifi_signal, Some(0));
    assert_eq!(upd.sim1_status.as_deref(), Some("POWOFF"));
    assert_eq!(upd.sim2_status.as_deref(), Some("NS"));

    assert_eq!(
        split_hw_ver("X31v126"),
        (Some("X31".into()), Some("v126".into()))
    );
    assert_eq!(split_hw_ver("1.0.0"), (None, Some("1.0.0".into())));
    assert_eq!(split_hw_ver(""), (None, None));
    assert_eq!(decode_ssid("a+b%20c"), "a+b c");
    assert_eq!(sim_availability("NOSIM", true), ("nosim", false));
    assert_eq!(sim_availability("NOSIM", false), ("nosim", false));
    assert_eq!(sim_availability("POWOFF", true), ("offline", false));
    assert_eq!(sim_availability("OK", false), ("offline", false));
    assert_eq!(sim_availability("", true), ("unknown", true));
    assert_eq!(sim_availability("", false), ("offline", false));
}
