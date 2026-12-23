//! 阶段2 A路集成测试：扫描 + groups/numbers/alias/group/delete。
//! spawn_mock（假设备）+ 临时 DB + 登录 fixture（仿 top5.rs）。
//! 全部 mock 假设，未真机验证：Digest realm=asyncesp、fetch_token、
//! stat devId/SIM 字段形态均按 mock/原版代码假设。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Method, Request, StatusCode};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::devices::{NewDevice, StatUpdate};
use lvyou_smsweb_rust::mock_device::{spawn_mock, MockConfig, MockHandle};
use lvyou_smsweb_rust::{build_app, AppState};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);
const UI_PASS: &str = "Str0ng!pass-stage2";

struct Fixture {
    app: axum::Router,
    state: std::sync::Arc<AppState>,
    mock: MockHandle,
    mock_port: u16,
    cookie: String,
    csrf: String,
}

async fn fixture_with(mock_cfg: MockConfig, dev_loopback: bool) -> Fixture {
    let (addr, mock) = spawn_mock(mock_cfg).await;
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lvyou-stage2-scan-{}-{n}", std::process::id()));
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
    if dev_loopback {
        map.insert("BMDEVALLOWLOOPBACK".to_string(), "1".to_string());
    }
    map.insert("BMCTRLTIMEOUTMS".to_string(), "3000".to_string());
    let config = Config::from_map(&map).expect("config");
    let state = AppState::new(config).expect("state");
    let app = build_app(state.clone());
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
        mock_port: addr.port(),
        cookie: auth,
        csrf,
    }
}

async fn fixture() -> Fixture {
    fixture_with(MockConfig::default(), true).await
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

    /// 启动扫描并轮询至终态（done/cancelled/error），返回 status JSON。
    async fn scan_and_wait(&self, payload: serde_json::Value) -> serde_json::Value {
        let (status, v, raw) = self.post("/api/scan/start", payload).await;
        assert_eq!(status, StatusCode::OK, "scan start: {raw}");
        let scan_id = v["scanId"].as_str().expect("scanId").to_string();
        self.wait_scan(&scan_id).await
    }

    async fn wait_scan(&self, scan_id: &str) -> serde_json::Value {
        for _ in 0..200 {
            let (status, v, raw) = self.get(&format!("/api/scan/status/{scan_id}")).await;
            assert_eq!(status, StatusCode::OK, "scan status: {raw}");
            let failed = v["failed"].as_u64().unwrap();
            let reasons = v["failure_reasons"].as_object().unwrap();
            assert_eq!(reasons.len(), 5);
            assert_eq!(
                [
                    "unreachable",
                    "timeout",
                    "unrecognized",
                    "auth_failed",
                    "other"
                ]
                .iter()
                .map(|key| reasons[*key].as_u64().unwrap())
                .sum::<u64>(),
                failed,
                "{raw}"
            );
            assert_eq!(v["probed"], v["found"].as_u64().unwrap() + failed, "{raw}");
            if !matches!(v["status"].as_str(), Some("running" | "saving")) {
                return v;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("scan {scan_id} did not finish in time");
    }

    fn insert_device(&self, dev: NewDevice) -> i64 {
        self.state.db.insert_device(&dev).expect("insert device")
    }

    fn audit_actions(&self) -> Vec<(String, String)> {
        self.state
            .db
            .list_audit(100)
            .expect("audit")
            .into_iter()
            .map(|a| (a.action, a.detail))
            .collect()
    }
}

#[tokio::test]
async fn scan_discovers_mock_saves_actual_credentials() {
    // mock 非默认凭据：落库必须是传入的探测凭据（修 F-04 写死 admin）
    let fx = fixture_with(
        MockConfig {
            user: "devuser".into(),
            password: " dev-pass-123 ".into(),
            ..MockConfig::default()
        },
        true,
    )
    .await;
    let st = fx
        .scan_and_wait(serde_json::json!({
            "cidr": "127.0.0.1/32",
            "port": fx.mock_port,
            "user": "devuser",
            "password": " dev-pass-123 ",
            "group": "shop",
        }))
        .await;
    assert_eq!(st["status"], "done", "{st}");
    assert_eq!(st["total"], 1);
    assert_eq!(st["probed"], 1);
    assert_eq!(st["found"], 1);
    assert_eq!(st["failed"], 0);
    assert_eq!(st["scanned"], 1, "scanned=真实已探测数");
    assert_eq!(st["total_ips"], 1);
    assert_eq!(st["devices"][0]["ip"], "127.0.0.1");
    assert_eq!(st["devices"][0]["devId"], "mockdev00001");
    assert_eq!(st["devices"][0]["devIdPlaceholder"], false);
    let id = st["devices"][0]["id"].as_i64().expect("saved id");
    let dev = fx.state.db.get_device(id).unwrap().expect("device row");
    assert_eq!(dev.user, "devuser");
    assert_eq!(dev.passwd, " dev-pass-123 ", "保留密码首尾空格");
    assert_eq!(
        dev.to_target().password,
        dev.passwd,
        "后续连接沿用验证过的密码"
    );
    assert_eq!(dev.ip, "127.0.0.1");
    assert_eq!(dev.port, fx.mock_port as i64);
    assert_eq!(dev.grp, "shop");
    assert!(dev.last_seen > 0, "touch lastSeen");
    // stat 回写 SIM（mock stat slotInfo）
    assert_eq!(dev.sim1number, "13800000001");
    assert_eq!(dev.sim2number, "13800000002");
    // 审计有 scan_start/scan_done 且不含凭据
    let audits = fx.audit_actions();
    assert!(audits.iter().any(|(a, _)| a == "scan_start"), "{audits:?}");
    assert!(audits.iter().any(|(a, _)| a == "scan_done"), "{audits:?}");
    assert!(
        audits.iter().all(|(_, d)| !d.contains("dev-pass-123")),
        "审计泄漏扫描凭据: {audits:?}"
    );
    // 设备列表 API 不返回 passwd/token
    let (status, _, raw) = fx.get("/api/devices").await;
    assert_eq!(status, StatusCode::OK);
    assert!(!raw.contains("dev-pass-123"), "API 泄漏 passwd: {raw}");
    assert!(!raw.contains("mock-token"), "API 泄漏 token: {raw}");
}

#[tokio::test]
async fn scan_rescan_default_creds_do_not_overwrite_stored_nondefault() {
    // mock 接受默认 admin/admin，但已存非默认凭据不得被默认覆盖
    let fx = fixture_with(
        MockConfig {
            user: "admin".into(),
            password: "admin".into(),
            ..MockConfig::default()
        },
        true,
    )
    .await;
    let id = fx.insert_device(NewDevice {
        dev_id: "mockdev00001".into(),
        grp: "auto".into(),
        ip: "127.0.0.1".into(),
        port: fx.mock_port as i64,
        user: "custom".into(),
        passwd: "custom-pass".into(),
        ..Default::default()
    });
    let st = fx
        .scan_and_wait(serde_json::json!({
            "cidr": "127.0.0.1/32",
            "port": fx.mock_port,
            // user/password 缺省 -> 默认 admin/admin
        }))
        .await;
    assert_eq!(st["status"], "done", "{st}");
    assert_eq!(st["found"], 1);
    assert_eq!(st["devices"][0]["id"], id, "重扫 upsert 同一行");
    let dev = fx.state.db.get_device(id).unwrap().unwrap();
    assert_eq!(dev.user, "custom", "默认凭据不得覆盖已存非默认 user");
    assert_eq!(
        dev.passwd, "custom-pass",
        "默认凭据不得覆盖已存非默认 passwd"
    );
    assert!(dev.last_seen > 0);
}

#[tokio::test]
async fn scan_wrong_password_not_found_and_counts_real() {
    let fx = fixture().await; // mock admin/mock-pass
                              // /30 主机 .1（mock）+.2（无服务）：错误密码 -> 两台都 failed
    let st = fx
        .scan_and_wait(serde_json::json!({
            "cidr": "127.0.0.0/30",
            "port": fx.mock_port,
            "user": "admin",
            "password": "wrong-pass",
        }))
        .await;
    assert_eq!(st["status"], "done", "{st}");
    assert_eq!(st["total"], 2);
    assert_eq!(st["probed"], 2);
    assert_eq!(st["found"], 0);
    assert_eq!(st["failed"], 2, "probed=found+failed 计数真实");
    assert_eq!(st["failure_reasons"]["auth_failed"], 1);
    assert_eq!(st["failure_reasons"]["unreachable"], 1);
    assert!(!st.to_string().contains("wrong-pass"));
    assert!(fx
        .audit_actions()
        .iter()
        .all(|(_, d)| !d.contains("wrong-pass")));
    assert_eq!(st["devices"].as_array().unwrap().len(), 0);
    let (_, total, _, _) = fx.state.db.list_devices(1, 10, "", "", 0).unwrap();
    assert_eq!(total, 0, "验证失败不得落库");

    // 正确密码扫 /30：一台 found、一台 failed
    let st = fx
        .scan_and_wait(serde_json::json!({
            "cidr": "127.0.0.0/30",
            "port": fx.mock_port,
            "user": "admin",
            "password": "mock-pass",
        }))
        .await;
    assert_eq!(st["status"], "done", "{st}");
    assert_eq!(st["total"], 2);
    assert_eq!(st["probed"], 2);
    assert_eq!(st["found"], 1);
    assert_eq!(st["failed"], 1);
    assert_eq!(st["failure_reasons"]["auth_failed"], 0);
    assert_eq!(st["failure_reasons"]["unreachable"], 1);
}

#[tokio::test]
async fn scan_separates_unrecognized_services_and_timeouts() {
    let fx = fixture_with(
        MockConfig {
            realm: "unknown-service".into(),
            ..MockConfig::default()
        },
        true,
    )
    .await;
    let target = serde_json::json!({"cidr":"127.0.0.1", "port":fx.mock_port});
    let unrecognized = fx.scan_and_wait(target.clone()).await;
    assert_eq!(unrecognized["failure_reasons"]["unrecognized"], 1);
    assert!(!unrecognized.to_string().contains("unknown-service"));
    assert_eq!(fx.mock.requests_snapshot().len(), 1);
    fx.mock.set_delay_ms(4500);
    let timeout = fx.scan_and_wait(target).await;
    assert_eq!(timeout["failure_reasons"]["timeout"], 1);
    assert_eq!(timeout["save_failed"], 0);
}

#[tokio::test]
async fn save_errors_are_separate_from_probe_failures() {
    let fx = fixture().await;
    fx.state
        .db
        .lock_conn()
        .execute_batch(
            "CREATE TEMP TRIGGER reject_test_insert BEFORE INSERT ON devices
             BEGIN SELECT RAISE(ABORT, 'simulated storage failure'); END;",
        )
        .unwrap();
    let st = fx
        .scan_and_wait(serde_json::json!({
            "cidr":"127.0.0.1", "port":fx.mock_port, "password":"mock-pass"
        }))
        .await;
    assert_eq!(st["status"], "error", "{st}");
    assert_eq!(st["found"], 1);
    assert_eq!(st["save_failed"], 1);
    assert_eq!(st["failed"], 0);
}

#[tokio::test]
async fn scan_rejects_public_ipv6_oversize_domain() {
    let fx = fixture().await;
    for (payload, needle) in [
        (serde_json::json!({"cidr": "8.8.8.0/24"}), "私网"),
        (serde_json::json!({"cidr": "192.169.1.0/24"}), "私网"),
        (serde_json::json!({"cidr": "fd00::/126"}), "IPv6"),
        (serde_json::json!({"cidr": "2001:db8::/32"}), "IPv6"),
        (serde_json::json!({"cidr": "192.168.0.0/21"}), "上限"),
        (serde_json::json!({"cidr": "10.0.0.0/8"}), "上限"),
        (serde_json::json!({"cidr": "example.com/24"}), "无效的网段"),
        (serde_json::json!({"cidr": "192.168.1.0/33"}), "无效的网段"),
        (
            serde_json::json!({"cidr": "192.168.1.0/24", "port": 0}),
            "port",
        ),
        (
            serde_json::json!({"cidr": "192.168.1.0/24", "concurrency": 33}),
            "concurrency",
        ),
        (
            serde_json::json!({"cidr": "192.168.1.0/24", "timeout_ms": 10}),
            "timeout_ms",
        ),
    ] {
        let (status, v, raw) = fx.post("/api/scan/start", payload).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
        assert!(
            v["detail"].as_str().unwrap_or("").contains(needle),
            "detail 应含 {needle}: {raw}"
        );
    }
    // 未知扫描任务 404
    let (status, v, _) = fx.get("/api/scan/status/000000000000").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(v["detail"], "扫描任务不存在");
    let (status, _, _) = fx
        .post("/api/scan/cancel/000000000000", serde_json::json!({}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn scan_loopback_rejected_without_dev_mode() {
    let fx = fixture_with(MockConfig::default(), false).await;
    let (status, v, raw) = fx
        .post(
            "/api/scan/start",
            serde_json::json!({"cidr": "127.0.0.1/32", "port": fx.mock_port}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}");
    assert!(
        v["detail"].as_str().unwrap().contains("BMDEVALLOWLOOPBACK"),
        "{raw}"
    );
}

#[tokio::test]
async fn scan_cancel_and_single_active_limit() {
    let fx = fixture().await;
    fx.mock.set_delay_ms(2000); // 指纹应答延迟，制造在途探测
    let (status, v, raw) = fx
        .post(
            "/api/scan/start",
            serde_json::json!({
                "cidr": "127.0.0.1/32",
                "port": fx.mock_port,
                "user": "admin",
                "password": "mock-pass",
                "concurrency": 1,
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    let scan_id = v["scanId"].as_str().unwrap().to_string();

    // 同一时刻第二个扫描 409
    let (status, v2, raw) = fx
        .post(
            "/api/scan/start",
            serde_json::json!({"cidr": "127.0.0.1/32", "port": fx.mock_port}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{raw}");
    assert!(v2["detail"].as_str().unwrap().contains("扫描任务"), "{raw}");

    // 取消 -> 终态 cancelled，在途探测不冒充 probed
    let (status, v3, raw) = fx
        .post(
            &format!("/api/scan/cancel/{scan_id}"),
            serde_json::json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v3["cancel_requested"], true);
    let st = fx.wait_scan(&scan_id).await;
    assert_eq!(st["status"], "cancelled", "{st}");
    assert_eq!(st["total"], 1);
    assert_eq!(st["probed"], 0, "被取消的在途探测不计数");
    assert_eq!(st["failed"], 0);
    assert_eq!(st["save_failed"], 0);
    assert_eq!(st["found"], 0);
    // 再次取消已结束任务幂等
    let (status, v4, _) = fx
        .post(
            &format!("/api/scan/cancel/{scan_id}"),
            serde_json::json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v4["status"], "cancelled");
    assert_eq!(v4["already_finished"], true);
    let audits = fx.audit_actions();
    assert!(audits.iter().any(|(a, _)| a == "scan_cancel"), "{audits:?}");
    assert!(
        audits.iter().any(|(a, _)| a == "scan_cancelled"),
        "{audits:?}"
    );
}

#[tokio::test]
async fn scan_start_rate_limited() {
    let fx = fixture().await;
    // 每 IP 6 次/60s；错误密码快速完成，逐个等终态避开单任务上限
    for i in 0..6 {
        let st = fx
            .scan_and_wait(serde_json::json!({
                "cidr": "127.0.0.1/32",
                "port": fx.mock_port,
                "user": "admin",
                "password": "wrong-pass",
            }))
            .await;
        assert_eq!(st["status"], "done", "第 {i} 次: {st}");
    }
    let (status, v, raw) = fx
        .post(
            "/api/scan/start",
            serde_json::json!({"cidr": "127.0.0.1/32", "port": fx.mock_port}),
        )
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{raw}");
    assert!(v["detail"].as_str().unwrap().contains("过于频繁"), "{raw}");
}

fn seed_number_devices(fx: &Fixture) -> (i64, i64, i64) {
    let a = fx.insert_device(NewDevice {
        dev_id: "devA".into(),
        grp: "shop".into(),
        ip: "192.168.1.10".into(),
        alias: "alpha".into(),
        user: "admin".into(),
        passwd: "mock-pass".into(),
        ..Default::default()
    });
    fx.state
        .db
        .update_device_stat(
            a,
            &StatUpdate {
                sim1number: Some("13800000001".into()),
                sim1operator: Some("CMCC".into()),
                sim2number: Some("13900000002".into()),
                sim2operator: Some("CUCC".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let b = fx.insert_device(NewDevice {
        dev_id: "devB".into(),
        grp: "office".into(),
        ip: "192.168.1.11".into(),
        alias: "beta".into(),
        user: "admin".into(),
        passwd: "mock-pass".into(),
        ..Default::default()
    });
    fx.state
        .db
        .update_device_stat(
            b,
            &StatUpdate {
                sim1number: Some("13700000003".into()),
                sim1operator: Some("CTCC".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let c = fx.insert_device(NewDevice {
        dev_id: "devC".into(),
        grp: "shop".into(),
        ip: "192.168.1.12".into(),
        alias: "gamma".into(),
        user: "admin".into(),
        passwd: "mock-pass".into(),
        ..Default::default()
    });
    (a, b, c)
}

#[tokio::test]
async fn groups_and_numbers_search_pagination() {
    let fx = fixture().await;
    let (a, b, _c) = seed_number_devices(&fx);

    let (status, v, raw) = fx.get("/api/devices/groups").await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["items"], serde_json::json!(["office", "shop"]));

    // 分页信封 + SQL 真分页
    let (status, v, raw) = fx.get("/api/numbers?page=1&page_size=2").await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["total"], 3);
    assert_eq!(v["pages"], 2);
    assert_eq!(v["items"].as_array().unwrap().len(), 2);
    assert_eq!(v["items"][0]["deviceId"], a);
    assert_eq!(v["items"][0]["deviceName"], "devA");
    assert_eq!(v["items"][0]["slot"], 1);
    let (status, v, _) = fx.get("/api/numbers?page=2&page_size=2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    assert_eq!(v["items"][0]["deviceId"], b);

    // 搜索：号码 / ip / alias / 运营商
    for (q, total) in [
        ("13800000001", 1),
        ("192.168.1.11", 1),
        ("alpha", 2),
        ("beta", 1),
        ("cmcc", 1),
        ("devB", 1),
        ("不存在xyz", 0),
        ("%25", 0), // % 转义后按字面匹配（URL 编码 %）
    ] {
        let (status, v, raw) = fx.get(&format!("/api/numbers?q={q}")).await;
        assert_eq!(status, StatusCode::OK, "{raw}");
        assert_eq!(v["total"], total, "q={q}: {raw}");
    }
    // group 过滤
    let (_, v, _) = fx.get("/api/numbers?group=shop").await;
    assert_eq!(v["total"], 2);
    let (_, v, _) = fx.get("/api/numbers?group=all").await;
    assert_eq!(v["total"], 3);
    // 分页参数校验
    for uri in [
        "/api/numbers?page=0",
        "/api/numbers?page_size=0",
        "/api/numbers?page_size=1001",
        "/api/numbers?page=abc",
    ] {
        let (status, _, raw) = fx.get(uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {raw}");
    }
    // numbers 不泄漏凭据
    let (_, _, raw) = fx.get("/api/numbers").await;
    assert!(!raw.contains("mock-pass"), "{raw}");
}

#[tokio::test]
async fn alias_and_group_update_validation_audit() {
    let fx = fixture().await;
    let id = fx.insert_device(NewDevice {
        dev_id: "devX".into(),
        grp: "auto".into(),
        ip: "192.168.1.20".into(),
        user: "admin".into(),
        passwd: "mock-pass".into(),
        ..Default::default()
    });

    let instance = fx.state.db.get_device(id).unwrap().unwrap().instance_id;
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{id}/alias"),
            serde_json::json!({"expected_instance_id": instance, "alias": "  新别名  "}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    assert_eq!(fx.state.db.get_device(id).unwrap().unwrap().alias, "新别名");

    // 空 alias 允许（原版）
    let (status, _, _) = fx
        .post(
            &format!("/api/devices/{id}/alias"),
            serde_json::json!({"expected_instance_id": instance, "alias": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // 超长/控制字符/缺字段/不存在
    let (status, v, _) = fx
        .post(
            &format!("/api/devices/{id}/alias"),
            serde_json::json!({"expected_instance_id": instance, "alias": "x".repeat(25)}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(v["detail"], "alias too long");
    let (status, _, _) = fx
        .post(
            &format!("/api/devices/{id}/alias"),
            serde_json::json!({"expected_instance_id": instance, "alias": "bad\u{0007}name"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = fx
        .post(&format!("/api/devices/{id}/alias"), serde_json::json!({}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, v, _) = fx
        .post(
            "/api/devices/99999/alias",
            serde_json::json!({"expected_instance_id": instance, "alias": "x"}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(v["detail"], "Device not found");

    // group：设置/空回 auto/超长/不存在
    let (status, v, raw) = fx
        .post(
            &format!("/api/devices/{id}/group"),
            serde_json::json!({"expected_instance_id": instance, "group": " shop "}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["group"], "shop");
    assert_eq!(fx.state.db.get_device(id).unwrap().unwrap().grp, "shop");
    let (status, v, _) = fx
        .post(
            &format!("/api/devices/{id}/group"),
            serde_json::json!({"expected_instance_id": instance, "group": ""}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["group"], "auto");
    let (status, _, _) = fx
        .post(
            &format!("/api/devices/{id}/group"),
            serde_json::json!({"expected_instance_id": instance, "group": "g".repeat(65)}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = fx
        .post(
            "/api/devices/99999/group",
            serde_json::json!({"expected_instance_id": instance, "group": "shop"}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let audits = fx.audit_actions();
    assert!(
        audits.iter().any(|(a, _)| a == "device_alias"),
        "{audits:?}"
    );
    assert!(
        audits.iter().any(|(a, _)| a == "device_group"),
        "{audits:?}"
    );
}

#[tokio::test]
async fn delete_and_batch_delete_missing_explicit() {
    let fx = fixture().await;
    let mk = |ip: &str, dev: &str| {
        fx.insert_device(NewDevice {
            dev_id: dev.into(),
            grp: "auto".into(),
            ip: ip.into(),
            user: "admin".into(),
            passwd: "mock-pass".into(),
            ..Default::default()
        })
    };
    let id1 = mk("192.168.1.31", "del1");
    let id2 = mk("192.168.1.32", "del2");
    let id3 = mk("192.168.1.33", "del3");

    let a = fx.state.db.get_device(id1).unwrap().unwrap().instance_id;
    let b = fx.state.db.get_device(id2).unwrap().unwrap().instance_id;
    let (status, v, raw) = fx
        .delete(&format!("/api/devices/{id1}?expected_instance_id={a}"))
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], true);
    assert!(fx.state.db.get_device(id1).unwrap().is_none());
    // 重复删除 404
    let (status, v, _) = fx
        .delete(&format!("/api/devices/{id1}?expected_instance_id={a}"))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(v["detail"], "Device not found");

    // 批量：缺失显式失败、去重保序、deleted 真实计数
    let (status, v, raw) = fx
        .post(
            "/api/devices/batch/delete",
            serde_json::json!({"device_ids": [id2, 99999, id2], "expected_instances":{(id2.to_string()):b,"99999":"missing"}, "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    // v5.2.1 P1-8：部分失败顶层 ok=false，与 results 口径一致
    assert_eq!(v["ok"], false);
    assert_eq!(v["deleted"], 1);
    let results = v["results"].as_array().unwrap();
    assert_eq!(results.len(), 2, "去重后逐台 results: {raw}");
    assert_eq!(results[0]["id"], id2);
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[0]["ip"], "192.168.1.32");
    assert_eq!(results[1]["id"], 99999);
    assert_eq!(results[1]["ok"], false);
    assert_eq!(results[1]["error"], "设备不存在");
    assert!(
        fx.state.db.get_device(id3).unwrap().is_some(),
        "未选设备保留"
    );

    // 空/缺失/超上限/非整数
    let (status, v, _) = fx
        .post(
            "/api/devices/batch/delete",
            serde_json::json!({"device_ids": [], "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(v["detail"], "device_ids required");
    let (status, _, _) = fx
        .post(
            "/api/devices/batch/delete",
            serde_json::json!({"confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let many: Vec<i64> = (1..=65).collect();
    let (status, v, _) = fx
        .post(
            "/api/devices/batch/delete",
            serde_json::json!({"device_ids": many, "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(v["detail"].as_str().unwrap().contains("64"), "{v}");
    let (status, _, _) = fx
        .post(
            "/api/devices/batch/delete",
            serde_json::json!({"device_ids": ["x"], "confirm": true}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let audits = fx.audit_actions();
    assert!(
        audits.iter().any(|(a, _)| a == "device_delete"),
        "{audits:?}"
    );
    assert!(
        audits.iter().any(|(a, _)| a == "device_batch_delete"),
        "{audits:?}"
    );
}

#[tokio::test]
async fn unauthenticated_401_and_csrf_403() {
    let fx = fixture().await;
    for (method, uri, body) in [
        (
            Method::POST,
            "/api/scan/start".to_string(),
            Some(serde_json::json!({"cidr": "127.0.0.1/32"}).to_string()),
        ),
        (Method::GET, "/api/scan/status/abc".to_string(), None),
        (
            Method::POST,
            "/api/scan/cancel/abc".to_string(),
            Some("{}".to_string()),
        ),
        (Method::GET, "/api/devices/groups".to_string(), None),
        (Method::GET, "/api/numbers".to_string(), None),
        (
            Method::POST,
            "/api/devices/1/alias".to_string(),
            Some(serde_json::json!({"alias": "x"}).to_string()),
        ),
        (
            Method::POST,
            "/api/devices/1/group".to_string(),
            Some(serde_json::json!({"group": "x"}).to_string()),
        ),
        (Method::DELETE, "/api/devices/1".to_string(), None),
        (
            Method::POST,
            "/api/devices/batch/delete".to_string(),
            Some(serde_json::json!({"device_ids": [1]}).to_string()),
        ),
    ] {
        let (status, _, raw) = send(&fx.app, req(method, &uri, body, None, None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}: {raw}");
    }
    // cookie 鉴权写请求无 CSRF 头 -> 403（全局中间件）
    let (status, _, raw) = send(
        &fx.app,
        req(
            Method::POST,
            "/api/scan/start",
            Some(serde_json::json!({"cidr": "127.0.0.1/32"}).to_string()),
            Some(&fx.cookie),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{raw}");
    assert!(
        fx.mock.requests_snapshot().is_empty(),
        "未登录/CSRF 失败不得触达设备"
    );
}

#[tokio::test]
async fn delete_rechecks_instance_after_waiting_for_scan() {
    let fx = fixture().await;
    let id = fx.insert_device(NewDevice {
        ip: "192.168.1.42".into(),
        dev_id: "original".into(),
        ..Default::default()
    });
    let old = fx.state.db.get_device(id).unwrap().unwrap().instance_id;
    let url = format!("/api/devices/{id}?expected_instance_id={old}");
    for invalid in [
        format!("/api/devices/{id}"),
        format!("/api/devices/{id}?expected_instance_id="),
        format!("{url}&expected_instance_id=unexpected"),
    ] {
        assert_eq!(fx.delete(&invalid).await.0, StatusCode::BAD_REQUEST);
    }
    let scan = lvyou_smsweb_rust::db::device_write_lock(id)
        .lock_owned()
        .await;
    let request = fx.delete(&url);
    tokio::pin!(request);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(10), &mut request)
            .await
            .is_err(),
        "必须等待同一设备的重扫结束"
    );
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute(
            "UPDATE devices SET instance_id='replacement',devId='new-unit' WHERE id=?1",
            [id],
        )
        .unwrap();
    drop(scan);
    let (status, v, _) = request.await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(v["detail"].as_str().unwrap().contains("身份已变化"));
    assert_eq!(
        fx.state.db.get_device(id).unwrap().unwrap().dev_id,
        "new-unit"
    );
}

#[tokio::test]
async fn batch_delete_requires_complete_snapshot_and_preserves_replacement() {
    use serde_json::json;
    let fx = fixture().await;
    let insert = |ip: &str| {
        fx.insert_device(NewDevice {
            ip: ip.into(),
            dev_id: ip.into(),
            ..Default::default()
        })
    };
    let one = insert("192.168.1.46");
    let two = insert("192.168.1.47");
    let a = fx.state.db.get_device(one).unwrap().unwrap().instance_id;
    let b = fx.state.db.get_device(two).unwrap().unwrap().instance_id;
    let endpoint = "/api/devices/batch/delete";
    let body = json!({"device_ids":[one,two], "confirm":true});
    assert_eq!(
        fx.post(endpoint, body.clone()).await.0,
        StatusCode::BAD_REQUEST
    );
    for wrong in [
        json!({(one.to_string()):a}),
        json!({(one.to_string()):a, (two.to_string()):""}),
        json!({(one.to_string()):a, (two.to_string()):false}),
        json!({(one.to_string()):a, "99999":b}),
        json!({(one.to_string()):a, (two.to_string()):b,"99999":b}),
    ] {
        let mut invalid = body.clone();
        invalid["expected_instances"] = wrong;
        assert_eq!(fx.post(endpoint, invalid).await.0, StatusCode::BAD_REQUEST);
    }
    assert!(fx.state.db.get_device(one).unwrap().is_some());
    assert!(fx.state.db.get_device(two).unwrap().is_some());
    fx.state
        .db
        .0
        .lock()
        .unwrap()
        .execute(
            "UPDATE devices SET instance_id='replaced',devId='new-unit' WHERE id=?1",
            [one],
        )
        .unwrap();
    let mut valid = body;
    valid["expected_instances"] = json!({(one.to_string()):a, (two.to_string()):b});
    let (status, v, raw) = fx.post(endpoint, valid).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(v["ok"], false);
    assert_eq!(v["deleted"], 1);
    assert_eq!(v["results"][0]["ok"], false);
    assert_eq!(v["results"][0]["ip"], "");
    assert!(v["results"][0]["error"]
        .as_str()
        .unwrap()
        .contains("身份已变化"));
    assert_eq!(v["results"][1]["ok"], true);
    assert_eq!(
        fx.state.db.get_device(one).unwrap().unwrap().dev_id,
        "new-unit"
    );
    assert!(fx.state.db.get_device(two).unwrap().is_none());
}

#[tokio::test]
async fn metadata_write_cannot_modify_reused_row() {
    let fx = fixture().await;
    let id = fx.insert_device(NewDevice {
        dev_id: "original".into(),
        ip: "192.168.1.201".into(),
        grp: "auto".into(),
        ..Default::default()
    });
    let old = fx.state.db.get_device(id).unwrap().unwrap().instance_id;
    fx.state.db.lock_conn().execute(
        "UPDATE devices SET instance_id='replacement-fixture' WHERE id=?1", [id]
    ).unwrap();
    for (route, body) in [
        ("alias", serde_json::json!({"alias":"wrong","expected_instance_id":old})),
        ("group", serde_json::json!({"group":"wrong","expected_instance_id":old})),
    ] {
        let (status, _, raw) = fx.post(&format!("/api/devices/{id}/{route}"), body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{raw}");
    }
    let (status, _, _) = fx.post(&format!("/api/devices/{id}/alias"), serde_json::json!({"alias":"wrong"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = fx.post(&format!("/api/devices/{id}/group"), serde_json::json!({"group":"all","expected_instance_id":"replacement-fixture"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let current = fx.state.db.get_device(id).unwrap().unwrap();
    assert_ne!(current.alias, "wrong");
    assert_eq!(current.grp, "auto");
}

#[tokio::test]
async fn active_scan_can_be_recovered_and_canceled_without_browser_storage() {
    let fx = fixture().await;
    let (status, value, raw) = fx.get("/api/scan/active").await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert!(value["job"].is_null());
    fx.state.db.lock_conn().execute(
        "INSERT INTO scan_jobs(scan_id,status,cidr,total,created_at) VALUES('restore-job','running','192.168.1.0/24',254,?1)",
        [lvyou_smsweb_rust::db::now_ts()]
    ).unwrap();
    let (status, value, raw) = fx.get("/api/scan/active").await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(value["job"]["scanId"],"restore-job");
    assert_eq!(value["job"]["status"],"running");
    let (status, value, raw) = fx.post("/api/scan/cancel/restore-job", serde_json::json!({})).await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(value["cancel_requested"],true);
    fx.state.db.lock_conn().execute("UPDATE scan_jobs SET status='done' WHERE scan_id='restore-job'", []).unwrap();
    let (_, value, _) = fx.get("/api/scan/active").await;
    assert!(value["job"].is_null());
}

#[tokio::test]
async fn displaced_endpoint_is_offline_and_cannot_be_selected_as_sim_sender() {
    let fx = fixture().await;
    let id = fx.insert_device(NewDevice {
        dev_id: "displaced-fixture".into(),
        ip: "__stale_1_2_3".into(),
        ..Default::default()
    });
    fx.state.db.lock_conn().execute(
        "UPDATE devices SET lastSeen=?2,sim1number='13800000001',sim1_status='Ready' WHERE id=?1",
        rusqlite::params![id,lvyou_smsweb_rust::db::now_ts()]
    ).unwrap();
    let (status, value, raw) = fx.get("/api/devices").await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(value["online_count"],0);
    assert_eq!(value["offline_count"],1);
    assert_eq!(value["items"][0]["status"],"offline");
    let (status, value, raw) = fx.get("/api/numbers").await;
    assert_eq!(status, StatusCode::OK, "{raw}");
    assert_eq!(value["items"][0]["available"],false);
}

#[tokio::test]
async fn app_reopen_terminates_orphan_scan_without_discarding_saved_results() {
    let fx=fixture().await;
    assert_eq!(fx.get("/api/scan/active").await.0,StatusCode::OK);
    fx.state.db.lock_conn().execute(
        "INSERT INTO scan_jobs(scan_id,status,progress,found,probed,total,devices_json,created_at)
         VALUES('synthetic-restart','saving','保存中',2,2,2,?1,?2)",
        rusqlite::params![serde_json::json!([{"id":42,"ip":"192.0.2.1"}]).to_string(),lvyou_smsweb_rust::db::now_ts()]
    ).unwrap();
    let (_,old,_)=fx.get("/api/scan/active").await;
    assert_eq!(old["job"]["status"],"saving");
    // No worker actually exists for this synthetic persisted row. Reopen the
    // database via the same AppState startup path used by systemd/Docker.
    let restarted=AppState::new(fx.state.config.clone()).unwrap();
    let app=build_app(restarted);
    let (status,_,raw)=send(&app,req(Method::GET,"/api/scan/active",None,Some(&fx.cookie),None)).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    let active:serde_json::Value=serde_json::from_str(&raw).unwrap();
    assert!(active["job"].is_null(),"{raw}");
    let (status,_,raw)=send(&app,req(Method::GET,"/api/scan/status/synthetic-restart",None,Some(&fx.cookie),None)).await;
    assert_eq!(status,StatusCode::OK,"{raw}");
    let old:serde_json::Value=serde_json::from_str(&raw).unwrap();
    assert_eq!(old["status"],"error","{raw}");
    assert!(old["progress"].as_str().unwrap_or("").contains("已保存 1 台"));
    assert_eq!(old["devices"][0]["id"],42);
    assert!(fx.mock.requests_snapshot().is_empty());
}
