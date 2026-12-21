//! lovexme/lvyou_smsweb Rust 重写——阶段0脚手架。
//! 原版一致优先；刻意偏离均为已确认 P0/P1 修复，逐项见 README。

pub mod auth;
pub mod comm_routes;
pub mod config;
pub mod config_routes;
pub mod ctrl;
pub mod db;
pub mod device_routes;
// v1.2 B/C 路模块（文件由 B/C 路交付，A 路 push.rs 调用其
// apply_sms_push / apply_call_push 冻结签名；集成前缺文件会编译失败）
pub mod devices;
pub mod error;
pub mod events_routes;
pub mod inbox_routes;
pub mod jobs;
pub mod mock_device;
pub mod network;
pub mod operations;
pub mod platform;
pub mod probe;
pub mod push;
pub mod regex_shim;
pub mod routes;
pub mod scan_routes;
pub mod snapshots;
pub mod upgrade;

use axum::middleware;
use axum::routing::{get, post};
use axum::Router;
use config::Config;
use db::Db;
use std::sync::{Arc, RwLock};

pub struct AppState {
    pub config: Config,
    started: std::time::Instant,
    pub db: Db,
    /// 当前 UI 口令 argon2 哈希（事实源在 DB settings，此为进程内缓存）。
    pub password_hash: RwLock<String>,
    /// CSRF HMAC 密钥（事实源在 DB settings，改密时轮换）。
    pub csrf_secret: RwLock<String>,
    pub ctrl: Arc<ctrl::CtrlClient>,
    pub(crate) probe_policy_changed: tokio::sync::Notify,
}

/// AppState 初始化已执行一次，长时间运行的容器每小时再清理一次。
pub fn start_retention(state: Arc<AppState>) {
    let days = state.config.push_retention_days;
    if days == 0 {
        return;
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            let s = state.clone();
            match tokio::task::spawn_blocking(move || s.db.cleanup_push_events(days, db::now_ts()))
                .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => eprintln!("push retention cleanup failed: {e}"),
                Err(e) => eprintln!("push retention task failed: {e}"),
            }
        }
    });
}

impl AppState {
    /// 打开 DB 并完成首次初始化：
    /// - DB 无口令哈希：校验初始口令（默认/未设置拒绝启动），
    ///   以 argon2 哈希落库。明文口令此后不再被使用。
    /// - DB 已有哈希：直接采用，env 中的旧口令被忽略（改密真正生效）。
    pub fn new(config: Config) -> Result<Arc<Self>, String> {
        let db = Db::open(&config.db_path)?;
        Self::with_db(config, db)
    }

    fn with_db(config: Config, db: Db) -> Result<Arc<Self>, String> {
        {
            let conn = db.lock_conn();
            operations::init(&conn).map_err(|e| e.to_string())?;
        }
        let password_hash = match db.get_setting(auth::SETTING_PASSWORD_HASH)? {
            Some(h) if !h.is_empty() => h,
            _ => {
                config
                    .validate_initial_password()
                    .map_err(|e| e.to_string())?;
                let initial = if config.ui_pass.is_empty() {
                    // 仅 BMINSECURE_DEFAULT_PASSWORD=1 本地开发路径。
                    "admin".to_string()
                } else {
                    config.ui_pass.clone()
                };
                let hash = auth::hash_password(&initial)?;
                db.set_setting(auth::SETTING_PASSWORD_HASH, &hash)?;
                hash
            }
        };
        let csrf_secret = match db.get_setting(auth::SETTING_CSRF_SECRET)? {
            Some(s) if !s.is_empty() => s,
            _ => {
                let secret = auth::new_secret()?;
                db.set_setting(auth::SETTING_CSRF_SECRET, &secret)?;
                secret
            }
        };
        // v1.2 A路：推送保留期启动清理（BMPUSHRETENTIONDAYS>0；
        // 0=不自动清理）。失败只告警不阻启动（事件库可后续手动清）。
        if config.push_retention_days > 0 {
            match db.cleanup_push_events(config.push_retention_days, db::now_ts()) {
                Ok(n) if n > 0 => eprintln!("push retention cleanup: deleted {n} rows"),
                Ok(_) => {}
                Err(e) => eprintln!("push retention cleanup failed: {e}"),
            }
        }
        let ctrl = Arc::new(ctrl::CtrlClient::new(
            std::time::Duration::from_millis(config.ctrl_timeout_ms.max(100)),
            config.dev_allow_loopback,
        ));
        Ok(Arc::new(AppState {
            started: std::time::Instant::now(),
            config,
            db,
            password_hash: RwLock::new(password_hash),
            csrf_secret: RwLock::new(csrf_secret),
            ctrl,
            probe_policy_changed: tokio::sync::Notify::new(),
        }))
    }
}

pub fn build_app(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/health", get(routes::health))
        .route("/api/deployment", get(routes::deployment))
        .route("/api/operations", get(operations::overview))
        .route("/api/probe-policy", get(probe::index).post(probe::save))
        .route(
            "/api/database",
            get(snapshots::index).post(snapshots::manual),
        )
        .route("/api/database/policy", post(snapshots::save))
        .route("/api/database/verify", post(snapshots::verify))
        .route("/api/login", post(routes::login))
        .route("/api/me", get(routes::me))
        .route("/api/logout", post(routes::logout))
        .route("/api/change-password", post(routes::change_password))
        .merge(device_routes::router())
        .merge(scan_routes::router())
        .merge(comm_routes::router())
        .merge(config_routes::router())
        .merge(platform::router())
        .merge(push::router())
        .merge(inbox_routes::router())
        .merge(events_routes::router())
        .merge(jobs::router())
        .fallback(routes::fallback)
        .layer(middleware::from_fn_with_state(state.clone(), jobs::record))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            routes::auth_middleware,
        ))
        .with_state(state)
}
