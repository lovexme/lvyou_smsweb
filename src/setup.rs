//! 全新空库可通过数据卷中的一次性设置码初始化。旧库缺失密码时仍拒绝启动。
//! 在 SQLite 写事务内核销设置码、保存密码和建立会话，避免并发覆盖或半完成。
use crate::{
    auth,
    config::{is_placeholder_secret, Config},
    db::{now_ts, Db},
    error::{ApiError, ApiResult},
    network, platform, routes, AppState,
};
use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, State},
    http::StatusCode,
    response::Response,
    Json,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{atomic::Ordering, Arc},
};

pub(crate) const KEY: &str = "lvyou_setup_code_hash";

pub(crate) fn needs_code(config: &Config) -> bool {
    config.ui_pass.is_empty() && !config.insecure_default_password
}

/// 在建表前和签发设置码前都检查，兼容初次建表中途断电的情况。
pub(crate) fn pending(conn: &Connection) -> rusqlite::Result<bool> {
    let has_table = |name: &str| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [name],
            |r| r.get::<_, bool>(0),
        )
    };
    if !has_table("settings")? {
        return Ok(false);
    }
    let marked: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM settings WHERE key=?1 AND (value='pending' OR length(value)=64))
          AND NOT EXISTS(SELECT 1 FROM settings WHERE key=?2)",
        [KEY, auth::SETTING_PASSWORD_HASH],
        |r| r.get(0),
    )?;
    if !marked {
        return Ok(false);
    }
    if has_table("devices")? {
        conn.query_row("SELECT NOT EXISTS(SELECT 1 FROM devices)", [], |r| r.get(0))
    } else {
        conn.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table'
             AND name NOT IN ('settings','sessions') AND name NOT LIKE 'sqlite_%')",
            [],
            |r| r.get(0),
        )
    }
}

fn code_path(db: &Path) -> PathBuf {
    let mut path = db.as_os_str().to_owned();
    path.push(".setup-code");
    PathBuf::from(path)
}

fn issue_code(db: &Path) -> Result<String, String> {
    let path = code_path(db);
    let code = &auth::new_secret()?[..32];
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", auth::new_token()?));
    let tmp = PathBuf::from(tmp);
    let error = |e| {
        format!(
            "无法写入设置码文件 {}，请检查数据卷权限: {e}",
            path.display()
        )
    };
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp).map_err(error)?;
    if let Err(e) = writeln!(file, "{code}")
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&tmp, &path))
    {
        let _ = fs::remove_file(&tmp);
        return Err(error(e));
    }
    Ok(auth::token_hash(code))
}

fn remove_code(db: &Path) {
    if let Err(e) = fs::remove_file(code_path(db)) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("设置码已失效，清理设置码文件失败，请手动删除: {e}");
        }
    }
}

pub(crate) fn credentials(config: &Config, db: &Db) -> Result<(String, String), String> {
    let mut conn = db.lock_conn();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let read = |key: &str| {
        tx.query_row("SELECT value FROM settings WHERE key=?1", [key], |r| {
            r.get::<_, String>(0)
        })
        .optional()
        .map_err(|e| e.to_string())
    };
    let save = |key: &str, value: &str| {
        tx.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)",
            [key, value],
        )
        .map_err(|e| e.to_string())
    };
    let pending = pending(&tx).map_err(|e| e.to_string())?;
    let hash = match read(auth::SETTING_PASSWORD_HASH)? {
        Some(h) if !h.is_empty() => h,
        None if pending && needs_code(config) && !config.require_existing_db => {
            save(KEY, &issue_code(&config.db_path)?)?;
            String::new()
        }
        _ => {
            config
                .validate_initial_password()
                .map_err(|e| e.to_string())?;
            let initial = if config.ui_pass.is_empty() {
                "admin"
            } else {
                &config.ui_pass
            };
            let hash = auth::hash_password(initial)?;
            save(auth::SETTING_PASSWORD_HASH, &hash)?;
            hash
        }
    };
    let secret = match read(auth::SETTING_CSRF_SECRET)? {
        Some(s) if !s.is_empty() => s,
        _ => {
            let s = auth::new_secret()?;
            save(auth::SETTING_CSRF_SECRET, &s)?;
            s
        }
    };
    if pending {
        tx.execute("DELETE FROM sessions", [])
            .map_err(|e| e.to_string())?;
        if !hash.is_empty() {
            tx.execute("DELETE FROM settings WHERE key=?1", [KEY])
                .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    if hash.is_empty() {
        eprintln!("首次启动：请从数据卷读取 {} 中的一次性设置码，到控制台设置管理员密码。未完成前重启会更换设置码。", code_path(&config.db_path).display());
    } else if pending {
        remove_code(&config.db_path);
    }
    Ok((hash, secret))
}

pub(crate) async fn status(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(
        json!({"ok":true,"required":state.setup_required.load(Ordering::Acquire),"version":routes::VERSION}),
    )
}

fn finished() -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "初始化已完成，请直接登录")
}

fn unavailable<T>(_: T) -> ApiError {
    ApiError::internal("无法完成初始化，请检查数据目录权限和可用空间后重试")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Inspect {
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Complete {
    code: String,
    password: String,
}

fn verify(state: &AppState, addr: SocketAddr, code: &str) -> ApiResult<String> {
    if !state.setup_required.load(Ordering::Acquire) {
        return Err(finished());
    }
    let ip = addr.ip().to_string();
    if !platform::rate_check_and_add(state, "setup_ip", &ip, 5, 60).map_err(unavailable)? {
        return Err(ApiError::too_many_requests(
            "设置码尝试过于频繁，请稍后重试",
        ));
    }
    let expected = state
        .db
        .get_setting(KEY)
        .map_err(unavailable)?
        .ok_or_else(finished)?;
    let digest = auth::token_hash(code.trim());
    if !auth::ct_eq(&expected, &digest) {
        return Err(ApiError::forbidden(
            "设置码不正确或已失效，请读取数据卷中最新的设置码",
        ));
    }
    let _ = platform::rate_release_one(state, "setup_ip", &ip);
    Ok(digest)
}

// 不直接回显反序列化错误，避免原始请求中的密码或设置码出现在响应里。
fn invalid_body(error: JsonRejection) -> ApiError {
    match error.status() {
        StatusCode::PAYLOAD_TOO_LARGE => ApiError::new(error.status(), "设置请求不能超过 16 KiB"),
        StatusCode::UNSUPPORTED_MEDIA_TYPE => {
            ApiError::new(error.status(), "请使用 application/json")
        }
        _ => ApiError::bad_request("设置请求格式错误，请检查提交字段"),
    }
}

pub(crate) async fn inspect(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    payload: Result<Json<Inspect>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    let Json(input) = payload.map_err(invalid_body)?;
    verify(&state, addr, &input.code)?;
    tokio::task::spawn_blocking(move || {
        let deployment = network::report(&state);
        if !state.setup_required.load(Ordering::Acquire) {
            return Err(finished());
        }
        Ok(Json(
            json!({"ok":true,"username":state.config.ui_user,"deployment":deployment}),
        ))
    })
    .await
    .map_err(unavailable)?
}

pub(crate) async fn complete(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    payload: Result<Json<Complete>, JsonRejection>,
) -> ApiResult<Response> {
    let Json(input) = payload.map_err(invalid_body)?;
    let digest = verify(&state, addr, &input.code)?;
    if input.password.chars().count() < 8 || input.password.trim().is_empty() {
        return Err(ApiError::bad_request("密码至少 8 个字符，不能全为空格"));
    }
    if is_placeholder_secret(&input.password) || input.password.trim() == "admin" {
        return Err(ApiError::bad_request("不能使用默认密码或模板中的占位密码"));
    }
    tokio::task::spawn_blocking(move || finish(&state, addr, &digest, &input.password))
        .await
        .map_err(unavailable)?
}

fn finish(state: &AppState, addr: SocketAddr, digest: &str, password: &str) -> ApiResult<Response> {
    let username = &state.config.ui_user;
    let mut current = state.password_hash.write().map_err(unavailable)?;
    if !current.is_empty() {
        return Err(finished());
    }
    let hash = auth::hash_password(password).map_err(unavailable)?;
    let token = auth::new_token().map_err(unavailable)?;
    let secret = auth::new_secret().map_err(unavailable)?;
    let exp = now_ts()
        .checked_add(state.config.token_ttl_seconds)
        .ok_or_else(|| ApiError::internal("登录有效期过长"))?;
    let mut csrf_secret = state.csrf_secret.write().map_err(unavailable)?;
    {
        let mut conn = state.db.lock_conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(unavailable)?;
        let n = tx
            .execute(
                "DELETE FROM settings WHERE key=?1 AND value=?2
             AND NOT EXISTS (SELECT 1 FROM settings WHERE key=?3)",
                [KEY, digest, auth::SETTING_PASSWORD_HASH],
            )
            .map_err(unavailable)?;
        if n != 1 {
            return Err(finished());
        }
        tx.execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2)",
            [auth::SETTING_PASSWORD_HASH, &hash],
        )
        .map_err(unavailable)?;
        tx.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)",
            [auth::SETTING_CSRF_SECRET, &secret],
        )
        .map_err(unavailable)?;
        tx.execute("DELETE FROM sessions", [])
            .map_err(unavailable)?;
        tx.execute(
            "INSERT INTO sessions(token_hash,username,exp) VALUES(?1,?2,?3)",
            params![auth::token_hash(&token), username, exp],
        )
        .map_err(unavailable)?;
        tx.commit().map_err(unavailable)?;
    }
    *current = hash;
    *csrf_secret = secret.clone();
    state.setup_required.store(false, Ordering::Release);
    drop(csrf_secret);
    drop(current);
    remove_code(&state.config.db_path);
    platform::record_audit_as(
        state,
        username,
        "initial_setup",
        None,
        &addr.ip().to_string(),
        "result=ok",
    );
    Ok(routes::session_response(state, username, &token, &secret))
}
