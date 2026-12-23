//! 首次设置的真实启动流程与 HTTP 中间件。每项测试独立使用临时 SQLite 库，无需监听端口。
use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, HeaderMap, Request, StatusCode},
    Router,
};
use lvyou_smsweb_rust::{auth, build_app, config::Config, db::now_ts, upgrade};
use serde_json::{json, Value};
use std::{collections::HashMap, fs, net::SocketAddr, path::PathBuf};
use tower::ServiceExt;

const STATUS: &str = "/api/setup/status";
const INSPECT: &str = "/api/setup/inspect";
const COMPLETE: &str = "/api/setup/complete";
const USER: &str = "nas-fixture";
const PASS: &str = " 保留首尾空格1! ";

struct Volume(PathBuf);

impl Volume {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("lvyou-setup-{}", auth::new_token().unwrap()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn config(&self) -> Config {
        self.mode_config("code")
    }

    fn mode_config(&self, mode: &str) -> Config {
        Config::from_map(&HashMap::from([
            (
                "BMDB".into(),
                self.0.join("panel.db").to_string_lossy().into_owned(),
            ),
            ("BMUIUSER".into(), USER.into()),
            ("BMSETUPMODE".into(), mode.into()),
            ("SERVER_PORT".into(), "18080".into()),
        ]))
        .unwrap()
    }

    fn code_file(&self) -> PathBuf {
        self.0.join("panel.db.setup-code")
    }

    fn code(&self) -> String {
        fs::read_to_string(self.code_file())
            .unwrap()
            .trim()
            .to_owned()
    }

    fn start(&self) -> Router {
        build_app(upgrade::start(self.config()).unwrap())
    }
}

impl Drop for Volume {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
}

impl Reply {
    fn ok(&self) {
        assert_eq!(self.status, StatusCode::OK);
        assert_eq!(self.body["ok"], true);
    }

    fn private(&self) {
        assert!(self
            .headers
            .get(header::CACHE_CONTROL)
            .is_some_and(|h| h.to_str().unwrap().contains("no-store")));
    }

    fn cookie(&self, name: &str) -> String {
        self.headers
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap())
            .find(|s| s.starts_with(&format!("{name}=")))
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    }
}

async fn send(app: &Router, path: &str, data: Value, cookies: &str, csrf: &str) -> Reply {
    let mut req = Request::builder().uri(path).extension(ConnectInfo(
        "127.0.0.1:12345".parse::<SocketAddr>().unwrap(),
    ));
    if !cookies.is_empty() {
        req = req.header(header::COOKIE, cookies);
    }
    if !csrf.is_empty() {
        req = req.header("x-csrf-token", csrf);
    }
    let body = if data.is_null() {
        Body::empty()
    } else {
        req = req
            .method("POST")
            .header(header::CONTENT_TYPE, "application/json");
        Body::from(data.to_string())
    };
    let resp = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let (parts, body) = resp.into_parts();
    let bytes = to_bytes(body, 1 << 20).await.unwrap();
    Reply {
        status: parts.status,
        headers: parts.headers,
        body: serde_json::from_slice(&bytes).unwrap(),
    }
}

async fn request(app: &Router, path: &str, data: Value) -> Reply {
    send(app, path, data, "", "").await
}

async fn login(app: &Router, password: &str) -> StatusCode {
    request(
        app,
        "/api/login",
        json!({"password":password}),
    )
    .await
    .status
}

async fn complete(app: &Router, code: &str, password: &str) -> Reply {
    request(app, COMPLETE, json!({"code":code,"password":password})).await
}

#[tokio::test]
async fn pending_is_private_and_rotates_on_restart() {
    let volume = Volume::new();
    let app = volume.start();
    let code = volume.code();
    assert!(code.len() == 32 && code.bytes().all(|c| c.is_ascii_hexdigit()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(volume.code_file())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let status = request(&app, STATUS, Value::Null).await;
    status.private();
    assert_eq!(
        status.body,
        json!({"ok":true,"required":true,"code_required":true,"mode":"code","version":env!("CARGO_PKG_VERSION")})
    );
    for path in [
        "/api/me",
        "/api/deployment",
        "/api/devices",
        "/api/push/device",
    ] {
        assert_eq!(
            request(&app, path, Value::Null).await.status,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }
    assert_eq!(login(&app, "admin").await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        request(&app, "/api/health", Value::Null).await.body["db"],
        "ok"
    );
    drop(app);

    let app = volume.start();
    let latest = volume.code();
    assert!(code != latest);
    assert_eq!(
        complete(&app, &code, PASS).await.status,
        StatusCode::FORBIDDEN
    );
    let inspect = request(&app, INSPECT, json!({"code": format!(" {latest}\n")})).await;
    inspect.ok();
    inspect.private();
    assert_eq!(inspect.body["username"], USER);
    assert_eq!(inspect.body["deployment"]["port"], 18080);
    assert!(inspect.body["deployment"]["network"]["interfaces"].is_array());
    assert!(!inspect.body.to_string().contains(&latest));
    assert!(!inspect.headers.contains_key(header::SET_COOKIE));
}

#[tokio::test]
async fn setup_code_is_never_a_static_asset() {
    let volume = Volume::new();
    let mut cfg = volume.config();
    cfg.static_dir = Some(volume.0.clone());
    let app = build_app(upgrade::start(cfg).unwrap());
    assert!(volume.code_file().is_file());
    for path in ["/panel.db.setup-code", "/static/panel.db.setup-code"] {
        assert_eq!(
            request(&app, path, Value::Null).await.status,
            StatusCode::NOT_FOUND
        );
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(volume.code_file(), volume.0.join("alias.txt")).unwrap();
        assert_eq!(
            request(&app, "/static/alias.txt", Value::Null).await.status,
            StatusCode::NOT_FOUND
        );
    }
}

#[tokio::test]
async fn attempts_are_limited_across_both_setup_actions() {
    let volume = Volume::new();
    let app = volume.start();
    for i in 0..5 {
        let reply = if i % 2 == 0 {
            request(&app, INSPECT, json!({"code":"wrong"})).await
        } else {
            complete(&app, "wrong", PASS).await
        };
        assert_eq!(reply.status, StatusCode::FORBIDDEN);
        reply.private();
        assert!(!reply.headers.contains_key(header::SET_COOKIE));
    }
    assert_eq!(
        complete(&app, &volume.code(), PASS).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        request(&app, STATUS, Value::Null).await.body["required"],
        true
    );
}

#[tokio::test]
async fn setup_validates_password_and_retires_code_with_csrf_session() {
    let volume = Volume::new();
    let state = upgrade::start(volume.config()).unwrap();
    let app = build_app(state.clone());
    let code = volume.code();
    for pw in [
        "admin",
        "",
        "        ",
        "中文密码仅七字",
        "CHANGE_ME_STRONG_PASSWORD",
    ] {
        assert_eq!(
            complete(&app, &code, pw).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    let unexpected = request(
        &app,
        COMPLETE,
        json!({"code": code, "password": PASS, "port": 1234}),
    )
    .await;
    assert!(unexpected.status.is_client_error());
    let stale = auth::token_hash("old-session");
    state
        .db
        .insert_session(&stale, USER, now_ts() + 3600)
        .unwrap();
    let reply = complete(&app, &code, PASS).await;
    reply.ok();
    reply.private();
    assert_eq!(reply.body["username"], USER);
    assert!(state.db.get_session(&stale).unwrap().is_none());
    assert!(!volume.code_file().exists());
    for secret in [&code[..], PASS] {
        assert!(!reply.body.to_string().contains(secret));
    }
    assert!(reply.headers.get_all(header::SET_COOKIE).iter().any(|v| {
        let v = v.to_str().unwrap();
        v.starts_with("board_mgr_auth=") && v.contains("HttpOnly")
    }));
    let csrf = reply.cookie("board_mgr_csrf");
    let cookies = format!("{}; {csrf}", reply.cookie("board_mgr_auth"));
    let me = send(&app, "/api/me", Value::Null, &cookies, "").await;
    me.ok();
    assert_eq!(me.body["username"], USER);
    assert_eq!(
        request(&app, STATUS, Value::Null).await.body["required"],
        false
    );
    assert_eq!(
        complete(&app, &code, "unwanted-change").await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        request(&app, INSPECT, json!({"code":code})).await.status,
        StatusCode::CONFLICT
    );
    let change = json!({"current_password":PASS,"new_password":"new-fixture-password!"});
    assert_eq!(
        send(&app, "/api/change-password", change.clone(), &cookies, "")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    send(
        &app,
        "/api/change-password",
        change,
        &cookies,
        csrf.split_once('=').unwrap().1,
    )
    .await
    .ok();
}

#[tokio::test]
async fn completed_volume_keeps_its_account_when_environment_changes() {
    let volume = Volume::new();
    let app = volume.start();
    complete(&app, &volume.code(), PASS).await.ok();
    drop(app);
    let mut cfg = volume.config();
    cfg.require_existing_db = true;
    cfg.ui_pass = "replacement-from-compose".into();
    let app = build_app(upgrade::start(cfg).unwrap());
    assert!(!volume.code_file().exists());
    assert_eq!(
        request(&app, STATUS, Value::Null).await.body["required"],
        false
    );
    assert_eq!(login(&app, PASS).await, StatusCode::OK);
    for wrong in [PASS.trim(), "replacement-from-compose"] {
        assert_eq!(login(&app, wrong).await, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_finish_requests_can_only_create_one_admin() {
    let volume = Volume::new();
    let app = volume.start();
    let code = volume.code();
    let other = "other-fixture-pass!";
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let submit = |password: &'static str| {
        let (app, code, barrier) = (app.clone(), code.clone(), barrier.clone());
        tokio::spawn(async move {
            barrier.wait().await;
            complete(&app, &code, password).await
        })
    };
    let (a, b) = tokio::try_join!(submit(PASS), submit(other)).unwrap();
    let (winner, loser, pw) = if a.status.is_success() {
        (a, b, PASS)
    } else {
        (b, a, other)
    };
    winner.ok();
    assert_eq!(loser.status, StatusCode::CONFLICT);
    assert!(!loser.headers.contains_key(header::SET_COOKIE));
    drop(app);
    assert_eq!(login(&volume.start(), pw).await, StatusCode::OK);
}

#[tokio::test]
async fn failure_to_create_session_rolls_back_password_and_code() {
    let volume = Volume::new();
    let state = upgrade::start(volume.config()).unwrap();
    let app = build_app(state.clone());
    let code = volume.code();
    state
        .db
        .lock_conn()
        .execute_batch(
            "CREATE TRIGGER fail_session BEFORE INSERT ON sessions
       BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;",
        )
        .unwrap();
    let failed = complete(&app, &code, PASS).await;
    assert!(failed.status.is_server_error());
    assert!(!failed.headers.contains_key(header::SET_COOKIE));
    assert!(state
        .db
        .get_setting(auth::SETTING_PASSWORD_HASH)
        .unwrap()
        .is_none());
    assert!(volume.code() == code);
    state
        .db
        .lock_conn()
        .execute_batch("DROP TRIGGER fail_session")
        .unwrap();
    complete(&app, &code, PASS).await.ok();
}

#[test]
fn failed_code_write_can_resume_on_the_same_volume() {
    let volume = Volume::new();
    // 即使以 root 运行，目标为目录也能稳定模拟 NAS 卷上写入失败。
    fs::create_dir(volume.code_file()).unwrap();
    assert!(upgrade::start(volume.config()).is_err());
    assert!(volume.config().db_path.is_file());
    assert!(fs::read_dir(&volume.0).unwrap().all(|entry| !entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".tmp")));
    fs::remove_dir(volume.code_file()).unwrap();
    let state = upgrade::start(volume.config()).unwrap();
    assert!(state
        .db
        .get_setting(auth::SETTING_PASSWORD_HASH)
        .unwrap()
        .is_none());
    assert_eq!(volume.code().len(), 32);
}

#[test]
fn no_new_wizard_for_required_or_preexisting_unmarked_volumes() {
    let volume = Volume::new();
    let mut cfg = volume.config();
    cfg.require_existing_db = true;
    assert!(upgrade::start(cfg.clone()).is_err());
    assert!(!cfg.db_path.exists());
    drop(volume.start());
    assert!(upgrade::start(cfg).is_err());

    // 旧设备库没有管理员口令，也没有本版本的首次设置标记。
    let old = Volume::new();
    let db = rusqlite::Connection::open(old.config().db_path).unwrap();
    db.execute_batch(
        "CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
      CREATE TABLE devices(id INTEGER PRIMARY KEY);INSERT INTO devices VALUES(42);",
    )
    .unwrap();
    assert!(upgrade::start(old.config()).is_err());
    assert!(!old.code_file().exists());
    assert_eq!(
        db.query_row("SELECT id FROM devices", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        42
    );
}

#[tokio::test]
async fn configured_password_bypasses_setup_on_new_or_pending_install() {
    for pending in [false, true] {
        let volume = Volume::new();
        if pending {
            drop(volume.start());
        }
        let mut cfg = volume.config();
        cfg.ui_pass = PASS.into();
        let app = build_app(upgrade::start(cfg).unwrap());
        assert!(!volume.code_file().exists());
        assert_eq!(
            request(&app, STATUS, Value::Null).await.body["required"],
            false
        );
        assert_eq!(login(&app, PASS).await, StatusCode::OK);
    }
}

#[tokio::test]
async fn startup_removes_stale_setup_code_and_keeps_completed_session() {
    let volume = Volume::new();
    let app = volume.start();
    let pending_health = request(&app, "/api/health", Value::Null).await;
    assert_eq!(pending_health.status, StatusCode::OK);
    assert_eq!(pending_health.body["status"], "ok");
    assert_eq!(pending_health.body["db"], "ok");
    assert_eq!(request(&app, STATUS, Value::Null).await.body["required"], true);
    let code = volume.code();
    let reply = complete(&app, &code, PASS).await;
    reply.ok();
    let token_cookie = reply.cookie("board_mgr_auth");
    assert!(!volume.code_file().exists());
    drop(app);

    // Synthetic on-disk result of termination between SQLite COMMIT and unlink.
    fs::write(volume.code_file(), format!("{code}\n")).unwrap();
    let restarted = volume.start();
    assert!(!volume.code_file().exists());
    assert_eq!(
        request(&restarted, STATUS, Value::Null).await.body["required"],
        false
    );
    let ready_health = request(&restarted, "/api/health", Value::Null).await;
    assert_eq!(ready_health.status, StatusCode::OK);
    assert_eq!(ready_health.body["status"], pending_health.body["status"]);
    assert_eq!(ready_health.body["db"], pending_health.body["db"]);
    send(&restarted, "/api/me", Value::Null, &token_cookie, "").await.ok();
    assert_eq!(complete(&restarted, &code, "unwanted-change").await.status, StatusCode::CONFLICT);

    // Unexpected objects at the sidecar path must not be recursively removed
    // or block access to the configured database.
    drop(restarted);
    fs::create_dir(volume.code_file()).unwrap();
    let restarted = volume.start();
    assert!(volume.code_file().is_dir());
    send(&restarted, "/api/me", Value::Null, &token_cookie, "").await.ok();
}

// The direct wizard deliberately authorizes only first setup of a *new* volume
// via a direct private connection and same-origin literal LAN address. It is
// not an alternative to login, nor is it enabled on an earlier code-pending DB.
async fn lan_post(app: &Router, path: &str, data: Value, remote: &str, host: &str, origin: Option<&str>, forward: bool) -> Reply {
    let mut req = Request::builder().method("POST").uri(path)
        .extension(ConnectInfo(remote.parse::<SocketAddr>().unwrap()))
        .header(header::HOST, host).header(header::CONTENT_TYPE, "application/json");
    if let Some(origin) = origin { req = req.header(header::ORIGIN, origin); }
    if forward { req = req.header("x-forwarded-for", "203.0.113.1"); }
    let resp = app.clone().oneshot(req.body(Body::from(data.to_string())).unwrap()).await.unwrap();
    let (parts, body) = resp.into_parts();
    let bytes = to_bytes(body, 1 << 20).await.unwrap();
    Reply { status: parts.status, headers: parts.headers, body: serde_json::from_slice(&bytes).unwrap() }
}

#[tokio::test]
async fn explicit_lan_wizard_requires_no_code_and_rejects_nonlocal_or_cross_origin() {
    let volume = Volume::new();
    let mut cfg = volume.config();
    cfg.setup_code_required = false;
    cfg.setup_lan_only = true;
    let app = build_app(upgrade::start(cfg.clone()).unwrap());
    assert_eq!(request(&app, STATUS, Value::Null).await.body["code_required"], false);
    assert!(!volume.code_file().exists());
    drop(app);
    let mut guarded = cfg.clone();
    guarded.require_existing_db = true;
    assert!(upgrade::start(guarded).is_err());
    let app = build_app(upgrade::start(cfg.clone()).unwrap());
    assert_eq!(request(&app, STATUS, Value::Null).await.body["code_required"], false);
    assert!(!volume.code_file().exists());
    for (remote, host, origin, forward) in [
        ("203.0.113.9:12345", "192.168.10.3:18080", Some("http://192.168.10.3:18080"), false),
        ("192.168.10.2:12345", "example.com", Some("https://example.com"), false),
        ("192.168.10.2:12345", "192.168.10.3:18080", Some("http://example.com"), false),
        ("192.168.10.2:12345", "192.168.10.3:18080", Some("https://192.168.10.3:18080"), false),
        ("192.168.10.2:12345", "192.168.10.3:18080", None, false),
        ("192.168.10.2:12345", "192.168.10.3:18080", Some("http://192.168.10.3:18080"), true),
    ] {
        for path in [INSPECT, COMPLETE] {
            let body = if path == COMPLETE { json!({"password": PASS}) } else { json!({}) };
            assert_eq!(lan_post(&app, path, body, remote, host, origin, forward).await.status, StatusCode::FORBIDDEN);
        }
        // Rate limiter is per direct peer. Reset fixtures to avoid testing rate
        // thresholds here (covered independently) and start from same pending DB.
        rusqlite::Connection::open(&cfg.db_path).unwrap().execute("DELETE FROM rate_events WHERE scope='setup_ip'", []).unwrap();
    }
    let lan = "192.168.10.2:12345";
    let host = "192.168.10.3:18080";
    let origin = Some("http://192.168.10.3:18080");
    lan_post(&app, INSPECT, json!({}), lan, host, origin, false).await.ok();
    lan_post(&app, COMPLETE, json!({"password": PASS}), lan, host, origin, false).await.ok();
    assert_eq!(lan_post(&app, COMPLETE, json!({"password": "Other-long-password"}), lan, host, origin, false).await.status, StatusCode::CONFLICT);
    drop(app);
    let reopened = build_app(upgrade::start(cfg).unwrap());
    assert_eq!(request(&reopened, STATUS, Value::Null).await.body["required"], false);
    assert_eq!(login(&reopened, PASS).await, StatusCode::OK);
}

#[tokio::test]
async fn old_pending_code_mode_never_silently_downgrades_on_upgrade() {
    let volume = Volume::new();
    drop(volume.start()); // code-mode pending from an earlier deployment
    let config = volume.mode_config("open");
    let app = build_app(upgrade::start(config).unwrap());
    assert_eq!(request(&app, STATUS, Value::Null).await.body["mode"], "code");
    assert_eq!(request(&app, STATUS, Value::Null).await.body["code_required"], true);
    assert!(volume.code_file().exists());
    assert_eq!(lan_post(&app, COMPLETE, json!({"password": PASS}), "192.168.10.2:12345", "192.168.10.3:18080", Some("http://192.168.10.3:18080"), false).await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn fresh_open_wizard_accepts_domain_https_and_proxy_then_closes() {
    let volume = Volume::new();
    let mut cfg = volume.config();
    cfg.setup_code_required = false;
    let app = build_app(upgrade::start(cfg.clone()).unwrap());
    assert_eq!(request(&app, STATUS, Value::Null).await.body["code_required"], false);
    assert_eq!(request(&app, STATUS, Value::Null).await.body["mode"], "open");
    assert!(!volume.code_file().exists());
    let remote = "203.0.113.9:12345";
    let host = "nas.example.test";
    for origin in [None, Some("null"), Some("https://other.example.test"), Some("https://nas.example.test/path")] {
        assert_eq!(lan_post(&app, INSPECT, json!({}), remote, host, origin, true).await.status, StatusCode::FORBIDDEN);
    }
    let origin = Some("https://nas.example.test");
    lan_post(&app, INSPECT, json!({}), remote, host, origin, true).await.ok();
    let completed = lan_post(&app, COMPLETE, json!({"password": PASS}), remote, host, origin, true).await;
    completed.ok();
    assert_eq!(completed.body["csrf_cookie_name"], "board_mgr_csrf");
    assert_eq!(lan_post(&app, COMPLETE, json!({"password": "Other-long-password"}), remote, host, origin, true).await.status, StatusCode::CONFLICT);
    drop(app);
    let reopened = build_app(upgrade::start(cfg).unwrap());
    assert_eq!(request(&reopened, STATUS, Value::Null).await.body["required"], false);
    assert_eq!(login(&reopened, PASS).await, StatusCode::OK);
}

#[tokio::test]
async fn old_pending_lan_mode_stays_protected_when_default_changes() {
    let volume = Volume::new();
    drop(build_app(upgrade::start(volume.mode_config("lan")).unwrap()));
    let app = build_app(upgrade::start(volume.mode_config(" ")).unwrap());
    assert_eq!(request(&app, STATUS, Value::Null).await.body["mode"], "lan");
    assert_eq!(request(&app, STATUS, Value::Null).await.body["code_required"], false);
    assert_eq!(lan_post(&app, INSPECT, json!({}), "203.0.113.9:12345", "nas.example.test", Some("https://nas.example.test"), true).await.status, StatusCode::FORBIDDEN);
    lan_post(&app, INSPECT, json!({}), "192.168.10.2:12345", "192.168.10.3:18080", Some("http://192.168.10.3:18080"), false).await.ok();
}

#[tokio::test]
async fn fresh_open_pending_can_be_tightened_to_code_without_later_downgrade() {
    let volume = Volume::new();
    let mut cfg = volume.config();
    cfg.setup_code_required = false;
    drop(build_app(upgrade::start(cfg.clone()).unwrap()));
    cfg.setup_code_required = true;
    drop(build_app(upgrade::start(cfg.clone()).unwrap()));
    assert!(volume.code_file().exists());
    cfg.setup_code_required = false;
    let app = build_app(upgrade::start(cfg).unwrap());
    assert_eq!(request(&app, STATUS, Value::Null).await.body["code_required"], true);
    assert_eq!(lan_post(&app, INSPECT, json!({}), "203.0.113.9:12345", "nas.example.test", Some("https://nas.example.test"), true).await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn operator_selected_mode_migrates_only_pending_lan_and_preserves_initialized_login() {
    let volume = Volume::new();
    drop(build_app(upgrade::start(volume.mode_config("lan")).unwrap()));
    let mut guarded = volume.mode_config("open");
    guarded.require_existing_db = true;
    assert!(upgrade::start(guarded).is_err());
    let app = build_app(upgrade::start(volume.mode_config("lan")).unwrap());
    assert_eq!(request(&app, STATUS, Value::Null).await.body["mode"], "lan");
    drop(app);

    // This explicit server-side choice is distinct from a missing/blank variable.
    let app = build_app(upgrade::start(volume.mode_config("open")).unwrap());
    assert_eq!(request(&app, STATUS, Value::Null).await.body["mode"], "open");
    assert!(!volume.code_file().exists());
    drop(app);
    let app = build_app(upgrade::start(volume.mode_config("")).unwrap());
    let status = request(&app, STATUS, Value::Null).await;
    status.private();
    assert_eq!(status.body["mode"], "open");
    assert_eq!(status.body["code_required"], false);
    let remote = "203.0.113.9:12345";
    let host = "nas.example.test";
    let origin = Some("https://nas.example.test");
    assert_eq!(lan_post(&app, INSPECT, json!({}), remote, host, Some("https://other.example.test"), true).await.status, StatusCode::FORBIDDEN);
    for (addr, origin) in [("192.0.2.1:12345", ("192.0.2.2:18080", "http://192.0.2.2:18080")), ("[2001:db8::1]:12345", ("[2001:db8::2]:18080", "http://[2001:db8::2]:18080"))] {
        lan_post(&app, INSPECT, json!({}), addr, origin.0, Some(origin.1), false).await.ok();
    }
    lan_post(&app, INSPECT, json!({}), remote, host, origin, true).await.ok();
    lan_post(&app, COMPLETE, json!({"password":PASS}), remote, host, origin, true).await.ok();
    assert_eq!(request(&app, STATUS, Value::Null).await.body["mode"], Value::Null);
    assert_eq!(lan_post(&app, COMPLETE, json!({"password":"Other-long-password"}), remote, host, origin, true).await.status, StatusCode::CONFLICT);
    drop(app);

    for mode in ["", "open", "lan", "code"] {
        let app = build_app(upgrade::start(volume.mode_config(mode)).unwrap());
        let status = request(&app, STATUS, Value::Null).await;
        assert_eq!(status.body["required"], false);
        assert_eq!(status.body["mode"], Value::Null);
        assert_eq!(login(&app, PASS).await, StatusCode::OK);
        assert!(!volume.code_file().exists());
    }
}

#[tokio::test]
async fn explicit_code_tightens_old_lan_and_cannot_be_widened_by_open() {
    let volume = Volume::new();
    drop(build_app(upgrade::start(volume.mode_config("lan")).unwrap()));
    let app = build_app(upgrade::start(volume.mode_config("code")).unwrap());
    assert_eq!(request(&app, STATUS, Value::Null).await.body["mode"], "code");
    let previous = volume.code();
    drop(app);
    let app = build_app(upgrade::start(volume.mode_config("open")).unwrap());
    assert_eq!(request(&app, STATUS, Value::Null).await.body["mode"], "code");
    assert_ne!(volume.code(), previous);
    assert_eq!(complete(&app, &previous, PASS).await.status, StatusCode::FORBIDDEN);
    complete(&app, &volume.code(), PASS).await.ok();
}

#[test]
fn explicit_open_refuses_old_lan_marker_with_existing_devices() {
    let volume = Volume::new();
    drop(build_app(upgrade::start(volume.mode_config("lan")).unwrap()));
    let db = rusqlite::Connection::open(volume.mode_config("").db_path).unwrap();
    db.execute("INSERT INTO devices(devId,ip) VALUES('fixture','192.0.2.1')", []).unwrap();
    assert!(upgrade::start(volume.mode_config("open")).is_err());
    assert_eq!(db.query_row("SELECT value FROM settings WHERE key='lvyou_setup_code_hash'", [], |r| r.get::<_,String>(0)).unwrap(), "pending-lan");
    assert_eq!(db.query_row("SELECT count(*) FROM devices", [], |r| r.get::<_,i64>(0)).unwrap(), 1);
}
