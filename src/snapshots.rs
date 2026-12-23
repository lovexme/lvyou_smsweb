//! SQLite online snapshots. Manual copies are never pruned by the scheduler.
use crate::{
    db::now_ts,
    error::{ApiError, ApiResult},
    AppState,
};
use axum::{extract::State, Json};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

static LOCK: Mutex<()> = Mutex::new(());
const KEY: &str = "snapshot_policy_v55";
type ResultBox<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
#[derive(serde::Deserialize, serde::Serialize, Copy, Clone)]
pub struct Policy {
    hours: u64,
    keep: usize,
}
impl Policy {
    fn valid(self) -> bool {
        matches!(self.hours, 0 | 6 | 12 | 24 | 168) && (1..=90).contains(&self.keep)
    }
}

const DISABLED: Policy = Policy { hours: 0, keep: 7 };
// Only a malformed saved value degrades to disabled; a storage error still
// propagates. The user can repair the policy without editing SQLite by hand.
fn stored_policy(s: &AppState) -> ResultBox<Option<Policy>> {
    Ok(match s.db.get_setting(KEY)? {
        Some(p) => serde_json::from_str::<Policy>(&p)
            .ok()
            .filter(|p| p.valid()),
        None => Some(DISABLED),
    })
}

fn policy(s: &AppState) -> ResultBox<Policy> {
    stored_policy(s)?.ok_or_else(|| "无效备份策略，已暂停自动备份".into())
}
pub(crate) fn directory(db: &Path) -> PathBuf {
    let mut path = db.as_os_str().to_owned();
    path.push(".backups");
    PathBuf::from(path)
}
fn list(dir: &Path) -> ResultBox<Vec<(i64, bool, u64, String)>> {
    let mut items = Vec::new();
    if !dir.try_exists()? {
        return Ok(items);
    }
    for entry in fs::read_dir(dir)? {
        let e = entry?;
        if !e.file_type()?.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let Some((kind, stamp)) = name.strip_suffix(".sqlite").and_then(|x| x.split_once('-'))
        else {
            continue;
        };
        if !matches!(kind, "auto" | "manual") {
            continue;
        }
        if let Ok(ts) = stamp.parse::<i64>() {
            if ts > 0 && stamp == ts.to_string() {
                items.push((ts, kind == "auto", e.metadata()?.len(), name));
            }
        }
    }
    items.sort_unstable_by(|a, b| b.cmp(a));
    Ok(items)
}
// The list only consults metadata. A new process or a changed snapshot must
// not advertise an old verification result. Keep the cache bounded even if
// manual backups are never removed.
#[derive(Clone, PartialEq)]
struct Stamp {
    size: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

fn stamp(path: &Path) -> ResultBox<Stamp> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(path)?;
    if !m.is_file() {
        return Err("备份文件不可用".into());
    }
    Ok(Stamp {
        size: m.len(),
        modified: m.modified()?,
        #[cfg(unix)]
        identity: (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Health {
    Unchecked,
    Verified,
    Invalid,
    Unavailable,
}

static CHECKS: Mutex<Vec<(PathBuf, Stamp, Health)>> = Mutex::new(Vec::new());

fn remember(path: &Path, stamp: Stamp, result: Health) {
    let mut cache = CHECKS.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|(p, _, _)| p != path);
    if cache.len() >= 256 {
        cache.remove(0);
    }
    cache.push((path.to_owned(), stamp, result));
}

fn status(path: &Path) -> Health {
    let Ok(current) = stamp(path) else {
        return Health::Unavailable;
    };
    // SQLite accepts an empty file as a new database, never a valid backup.
    if current.size == 0 {
        return Health::Invalid;
    }
    CHECKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(p, s, _)| p == path && s == &current)
        .map_or(Health::Unchecked, |(_, _, result)| *result)
}

// The application creates its core tables on startup; other module tables
// (e.g. configuration snapshots and OTA ledgers) may be created lazily.
// Compare the copy against a source inventory as well as the known required
// schema, so an omitted lazily-created table/column cannot silently disappear.
type Schema = BTreeMap<String, BTreeSet<String>>;
fn schema(conn: &Connection) -> rusqlite::Result<Schema> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT GLOB 'sqlite_*'",
    )?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut tables = Schema::new();
    for name in names {
        let mut stmt = conn.prepare("SELECT lower(name) FROM pragma_table_xinfo(?1)")?;
        let columns = stmt
            .query_map([&name], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<BTreeSet<_>>>()?;
        tables.insert(name.to_ascii_lowercase(), columns);
    }
    Ok(tables)
}

fn has(schema: &Schema, table: &str, columns: &str) -> bool {
    schema.get(table).is_some_and(|existing| {
        columns
            .split_whitespace()
            .all(|name| existing.contains(name))
    })
}

fn primary_key(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT count(*)=1 AND coalesce(max(lower(name)=?2),0)=1
         FROM pragma_table_info(?1) WHERE pk>0",
        [table, column],
        |r| r.get(0),
    )
}

const PUSH_TABLES: &[(&str, &str)] = &[
    ("push_events", "id dedupe_key msg_type sub_type code device_id dev_id_text slot peer summary raw_json parse_status source_ip received_ts event_ts"),
    ("sms_inbox", "id event_id device_id dev_id_text slot peer content received_ts event_ts is_read"),
    ("sms_sent", "id request_key device_id dev_id_text slot phone content status detail created_ts updated_ts last_event_id"),
    ("call_records", "id call_key device_id dev_id_text direction slot peer state started_ts answered_ts ended_ts duration_secs last_event_id updated_ts"),
];

const CURRENT_TABLES: &[(&str, &str)] = &[
    ("devices", "id devid grp ip port mac user passwd status lastseen sim1number sim1operator sim1signal sim1_status sim1_plmn sim2number sim2operator sim2signal sim2_status sim2_plmn token model firmware_version current_wifi wifi_signal instance_id last_seen_source last_heartbeat_ts identity_unconfirmed alias created"),
    ("sessions", "token_hash username exp"),
    ("rate_events", "id scope rkey ts"),
    ("audit_log", "id ts action device_id ip detail"),
    ("ops_expired_incoming", "day total"),
    ("expired_sms_keys", "dedupe_key event_id expires_ts"),
    ("fleet_samples", "ts total online signal_sum signal_n"),
    ("fleet_history", "device_id ts online issues signal change instance_id"),
];

const LAZY_TABLES: &[(&str, &str)] = &[
    ("sms_push_links", "event_id sent_id msg_type device_id slot peer event_ts detail updated_ts"),
    ("sms_sent_mr", "sent_id device_id slot peer_norm mr created_ts updated_ts"),
    ("sms_part_receipts", "sent_id mr sms_st event_ts"),
    ("comm_ota_pending", "instance_id device_id candidate created_ts"),
    ("comm_sms_requests", "request_key fingerprint device_id status http_status response_json created_ts updated_ts"),
    ("comm_wifi_previews", "preview_id device_ids_json ssid pwd_hash used created_ts expires_ts identities_json"),
    ("config_previews", "preview_id created_ts expires_ts kind device_ids pattern replacement flags preset binding_hash items consumed"),
    ("config_snapshots", "id ts preview_id device_id ip original_config original_hash replaced_hash status binding"),
    ("enhanced_forward_previews", "preview_id created_ts expires_ts method device_ids identities payload_hash consumed"),
    ("batch_jobs", "id owner kind start_ms end_ms run results"),
    ("scan_jobs", "scan_id status progress cidr total probed found failed save_failed devices_json cancel_requested created_at finished_at failure_reasons_json"),
];

fn valid_credentials(conn: &Connection, upgrade: bool) -> rusqlite::Result<bool> {
    let hash = conn
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [crate::auth::SETTING_PASSWORD_HASH],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    match hash.as_deref() {
        Some(hash) if !hash.is_empty() => {
            use argon2::password_hash::PasswordHash;
            Ok(PasswordHash::new(hash).ok().is_some_and(|parsed| {
                matches!(
                    parsed.algorithm.as_str(),
                    "argon2id" | "argon2i" | "argon2d"
                ) && matches!(parsed.version, None | Some(16 | 19))
                    && parsed.salt.is_some()
                    && parsed.hash.is_some()
                    && argon2::Params::try_from(&parsed).is_ok()
            }))
        }
        // Upgrade backups can legitimately predate the login configuration.
        _ if upgrade => Ok(true),
        _ => crate::setup::pending(conn),
    }
}

fn valid_schema(conn: &Connection, tables: &Schema, upgrade: bool) -> rusqlite::Result<bool> {
    // Only the startup migration path may accept the historical device-only
    // database. The rest of the old schemas can also predate newer columns.
    if upgrade && crate::upgrade::is_legacy_device_db(conn)? {
        return primary_key(conn, "devices", "id");
    }
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let device_columns = if upgrade && version < 3 {
        // Earlier settings-bearing databases may omit optional device columns
        // that migrate_devices explicitly supplies. Keep the originals intact.
        "id ip"
    } else {
        "id devid grp ip user passwd sim1number sim2number lastseen"
    };
    if !has(tables, "settings", "key value")
        || !has(tables, "devices", device_columns)
        || !primary_key(conn, "settings", "key")?
        || !primary_key(conn, "devices", "id")?
        || !valid_credentials(conn, upgrade)?
    {
        return Ok(false);
    }
    if upgrade {
        // The v3 migration introduced these four tables. Older databases may
        // lack them but cannot contain structurally incomplete copies of them.
        return Ok(PUSH_TABLES.iter().all(|(table, columns)| {
            (version < 3 && !tables.contains_key(*table)) || has(tables, table, columns)
        }));
    }
    for (table, key) in [
        ("sessions", "token_hash"),
        ("rate_events", "id"),
        ("audit_log", "id"),
        ("ops_expired_incoming", "day"),
        ("expired_sms_keys", "dedupe_key"),
        ("fleet_samples", "ts"),
        ("push_events", "id"),
        ("sms_inbox", "id"),
        ("sms_sent", "id"),
        ("call_records", "id"),
    ] {
        if !primary_key(conn, table, key)? {
            return Ok(false);
        }
    }
    Ok(CURRENT_TABLES.iter().all(|(t, c)| has(tables, t, c))
        && PUSH_TABLES
            .iter()
            .all(|(t, c)| has(tables, t, c) && has(tables, t, "instance_id"))
        && has(tables, "call_records", "started_estimated")
        && LAZY_TABLES
            .iter()
            .all(|(t, c)| !tables.contains_key(*t) || has(tables, t, c)))
}

fn validate_copy_against(
    path: &Path,
    upgrade: bool,
    source: Option<&Schema>,
) -> rusqlite::Result<bool> {
    let check = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    let tables = schema(&check)?;
    Ok(valid_schema(&check, &tables, upgrade)?
        && source.is_none_or(|source| {
            source.iter().all(|(table, columns)| {
                tables
                    .get(table)
                    .is_some_and(|actual| columns.is_subset(actual))
            })
        })
        && check.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? == "ok")
}

pub(crate) fn validate_copy(path: &Path, allow_legacy: bool) -> rusqlite::Result<bool> {
    validate_copy_against(path, allow_legacy, None)
}

fn inspect(path: &Path) -> Health {
    use rusqlite::ErrorCode;
    let Ok(before) = stamp(path) else {
        return Health::Unavailable;
    };
    let result = match validate_copy(path, false) {
        Ok(true) => Health::Verified,
        Ok(false) => Health::Invalid,
        Err(e)
            if matches!(
                e.sqlite_error_code(),
                Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
            ) =>
        {
            Health::Invalid
        }
        Err(_) => Health::Unavailable,
    };
    if stamp(path).ok().as_ref() != Some(&before) {
        return Health::Unavailable;
    }
    remember(path, before, result);
    result
}

// true only when a new, validated snapshot was actually created.
fn create(db: &Path, auto: bool, p: Policy, ts: i64) -> ResultBox<bool> {
    if auto && p.hours == 0 {
        return Ok(false);
    }
    if !db.is_file() {
        return Err("找不到 SQLite 文件".into());
    }
    let dir = directory(db);
    if auto {
        if let Some((time, _, _, name)) = list(&dir)?
            .into_iter()
            .find(|(time, a, _, _)| *a && *time <= ts)
        {
            if ts - time < (p.hours * 3600) as i64 {
                let path = dir.join(&name);
                if status(&path) == Health::Verified || inspect(&path) == Health::Verified {
                    return Ok(false);
                }
                eprintln!("自动备份 {name} 不可用，准备重新备份");
            }
        }
    }
    let name = format!("{}-{ts}.sqlite", if auto { "auto" } else { "manual" });
    write_copy(db, &name, false)?;
    if auto {
        // Do not let corrupted files displace a valid backup from the retention set.
        let mut kept = 1;
        for (time, _, _, name) in list(&dir)?.into_iter().filter(|x| x.1) {
            if time >= ts {
                continue;
            }
            let path = dir.join(name);
            if kept >= p.keep {
                fs::remove_file(path)?;
            } else if inspect(&path) == Health::Verified {
                kept += 1;
            }
        }
    }
    Ok(true)
}
// 定时、手工和升级备份共用一致性复制、校验和持久化逻辑。
// 文件名由服务端生成，不能传入用户提供的路径。
pub(crate) fn write_copy(db: &Path, name: &str, allow_legacy: bool) -> ResultBox<()> {
    write_copy_with_part(db, name, &format!("{name}.part"), allow_legacy, false)
}

/// The caller must hold the source database's exclusive write reservation.
pub(crate) fn write_upgrade_copy(db: &Path, name: &str, part_name: &str) -> ResultBox<()> {
    write_copy_with_part(db, name, part_name, true, true)
}

fn write_copy_with_part(
    db: &Path,
    name: &str,
    part_name: &str,
    allow_legacy: bool,
    remove_interrupted_part: bool,
) -> ResultBox<()> {
    let dir = directory(db);
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&dir)?;
    // Persist the backup directory itself when it was just created. The DB's
    // parent already exists, even when BMDB is a relative filename.
    #[cfg(unix)]
    fs::File::open(
        dir.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new(".")),
    )?
    .sync_all()?;
    let dest = dir.join(name);
    if dest.try_exists()? {
        return Err("本秒已生成备份".into());
    }
    let part = dir.join(part_name);
    if remove_interrupted_part {
        match fs::symlink_metadata(&part) {
            Ok(meta) if meta.is_file() => fs::remove_file(&part)?,
            Ok(_) => return Err("升级备份临时路径不是普通文件".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    let mut opts = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.create_new(true).write(true).open(&part)?;
    let result = (|| -> ResultBox<()> {
        let source = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        source.busy_timeout(Duration::from_secs(5))?;
        let source_schema = schema(&source)?;
        source.execute("VACUUM INTO ?1", [part.to_str().ok_or("无法识别备份路径")?])?;
        drop(source);
        file.sync_all()?;
        drop(file);
        if !validate_copy_against(&part, allow_legacy, Some(&source_schema))? {
            return Err("备份校验失败".into());
        }
        fs::rename(&part, &dest)?;
        // Sync the new name, not just the SQLite contents, before deleting
        // any earlier recovery point. A crash can otherwise lose the rename.
        #[cfg(unix)]
        fs::File::open(&dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(part);
    }
    result?;
    if !allow_legacy {
        remember(&dest, stamp(&dest)?, Health::Verified);
    }
    Ok(())
}

fn failure(e: impl std::fmt::Display) -> ApiError {
    eprintln!("数据库备份任务出错 {e}");
    ApiError::internal("备份操作未完成，请检查磁盘空间、目录权限和服务日志")
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyRequest {
    name: String,
}

pub async fn verify(
    State(s): State<Arc<AppState>>,
    Json(request): Json<VerifyRequest>,
) -> ApiResult<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let _guard = LOCK
            .try_lock()
            .map_err(|_| ApiError::new(axum::http::StatusCode::CONFLICT, "备份或校验正在进行"))?;
        let dir = directory(&s.config.db_path);
        // Resolve from the same allow-list as the UI. Never open a supplied path.
        let (_, _, _, name) = list(&dir)
            .map_err(failure)?
            .into_iter()
            .find(|(_, _, _, name)| name == &request.name)
            .ok_or_else(|| ApiError::not_found("未找到备份，请刷新列表"))?;
        let health = inspect(&dir.join(&name));
        Ok(Json(json!({"name": name,"health":health})))
    })
    .await
    .map_err(failure)?
}

async fn report(s: Arc<AppState>, manual: bool) -> ApiResult<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let path = &s.config.db_path;
        let dir = directory(path);
        let saved = stored_policy(&s).map_err(failure)?;
        let p = saved.unwrap_or(DISABLED);
        if manual {
            let _guard = LOCK.try_lock().map_err(|_| {
                ApiError::new(axum::http::StatusCode::CONFLICT, "备份或校验正在进行")
            })?;
            create(path, false, p, now_ts()).map_err(failure)?;
        }
        let rows = list(&dir).map_err(failure)?;
        let items: Vec<_> = rows
            .iter()
            .take(100)
            .map(|(ts, auto, size, name)| {
                json!({
                    "ts":ts, "auto":auto, "size":size, "name":name,
                    "health":status(&dir.join(name))
                })
            })
            .collect();
        Ok(Json(json!({
            "policy":p, "policy_invalid":saved.is_none(), "items":items, "total":rows.len(), "directory":dir,
            "last_error":s.db.get_setting("snapshot_error_v55").unwrap_or_default()
        })))
    })
    .await
    .map_err(failure)?
}
pub async fn index(State(s): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    report(s, false).await
}
pub async fn manual(State(s): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    report(s, true).await
}
pub async fn save(State(s): State<Arc<AppState>>, Json(p): Json<Policy>) -> ApiResult<Json<Value>> {
    if !p.valid() {
        return Err(ApiError::bad_request("备份周期或份数不正确"));
    }
    // Serialize the persisted policy with the scheduler's read, copy and
    // prune operation. Never acknowledge a new retention rule during pruning.
    let state = s.clone();
    tokio::task::spawn_blocking(move || {
        let _guard = LOCK.try_lock().map_err(|_| {
            ApiError::new(
                axum::http::StatusCode::CONFLICT,
                "备份或校验正在进行，请稍后保存策略",
            )
        })?;
        state
            .db
            .set_setting(KEY, &serde_json::to_string(&p).map_err(failure)?)
            .map_err(failure)
    })
    .await
    .map_err(failure)??;
    report(s, false).await
}
pub fn start(s: Arc<AppState>) {
    tokio::spawn(async move {
        loop {
            let state = s.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let Ok(_guard) = LOCK.try_lock() else { return };
                match policy(&state).and_then(|p| create(&state.config.db_path, true, p, now_ts()))
                {
                    Ok(false) => {}
                    Err(e) => {
                        let _ = failure(e);
                        let _ = state
                            .db
                            .set_setting("snapshot_error_v55", &now_ts().to_string());
                    }
                    Ok(true) => {
                        if state
                            .db
                            .get_setting("snapshot_error_v55")
                            .ok()
                            .flatten()
                            .is_some_and(|e| !e.is_empty())
                        {
                            let _ = state.db.set_setting("snapshot_error_v55", "");
                        }
                    }
                }
            })
            .await;
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn explicit_verification_is_limited_to_listed_files() -> ResultBox<()> {
        use crate::config::Config;
        let dir =
            std::env::temp_dir().join(format!("lv556-verify-{}-{}", std::process::id(), now_ts()));
        fs::create_dir(&dir)?;
        let path = dir.join("db.sqlite");
        let args = std::collections::HashMap::from([
            ("BMDB".into(), path.to_string_lossy().into_owned()),
            ("BMUIPASS".into(), "backup-556-fixture".into()),
        ]);
        let state = AppState::new(Config::from_map(&args).unwrap()).unwrap();
        state.db.set_setting(KEY, r#"{"hours":6,"keep":0}"#)?;
        assert!(policy(&state).is_err());
        let Json(view) = index(State(state.clone())).await?;
        assert_eq!(view["policy_invalid"], true);
        assert_eq!(view["policy"]["hours"], 0);
        {
            let _scheduler = LOCK.lock().unwrap();
            let err = save(State(state.clone()), Json(DISABLED))
                .await
                .unwrap_err();
            assert_eq!(err.status, axum::http::StatusCode::CONFLICT);
            assert!(policy(&state).is_err()); // Unacknowledged rule was not persisted.
        }
        let Json(repaired) = save(State(state.clone()), Json(DISABLED)).await?;
        assert_eq!(repaired["policy_invalid"], false);
        let Json(created) = manual(State(state.clone())).await?;
        assert_eq!(created["items"][0]["health"], "verified");
        let verify_file = |name: &str| {
            verify(
                State(state.clone()),
                Json(VerifyRequest { name: name.into() }),
            )
        };
        assert_eq!(
            verify_file("../db.sqlite").await.unwrap_err().status,
            axum::http::StatusCode::NOT_FOUND
        );
        let name = created["items"][0]["name"].as_str().unwrap();
        fs::write(directory(&path).join(name), b"malformed")?;
        assert_eq!(
            index(State(state.clone())).await?.0["items"][0]["health"],
            "unchecked"
        );
        assert_eq!(verify_file(name).await?.0["health"], "invalid");
        assert_eq!(
            index(State(state.clone())).await?.0["items"][0]["health"],
            "invalid"
        );
        drop(state);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn snapshot_health_is_read_only_and_invalidated_by_changes() -> ResultBox<()> {
        let dir =
            std::env::temp_dir().join(format!("lv556-check-{}-{}", std::process::id(), now_ts()));
        fs::create_dir(&dir)?;
        let path = dir.join("manual-1.sqlite");
        assert_eq!(inspect(&path), Health::Unavailable);
        assert!(!path.exists());
        Connection::open(&path)?
            .execute_batch("CREATE TABLE settings(x); CREATE TABLE devices(id);")?;
        let copy = fs::read(&path)?;
        assert_eq!(status(&path), Health::Unchecked);
        assert_eq!(inspect(&path), Health::Invalid);
        assert_eq!(status(&path), Health::Invalid);
        assert_eq!(fs::read(&path)?, copy);
        // A real application schema verifies, not merely two matching names.
        fs::remove_file(&path)?;
        drop(fixture_state(&path));
        let copy = fs::read(&path)?;
        assert_eq!(status(&path), Health::Unchecked);
        assert_eq!(inspect(&path), Health::Verified);
        assert_eq!(status(&path), Health::Verified);
        assert_eq!(fs::read(&path)?, copy);
        fs::write(&path, b"malformed")?;
        assert_eq!(status(&path), Health::Unchecked);
        assert_eq!(inspect(&path), Health::Invalid);
        assert_eq!(status(&path), Health::Invalid);
        fs::write(&path, [])?;
        assert_eq!(status(&path), Health::Invalid);
        #[cfg(unix)]
        {
            let link = dir.join("auto-1.sqlite");
            std::os::unix::fs::symlink(&path, &link)?;
            assert_eq!(inspect(&link), Health::Unavailable);
            assert_eq!(list(&dir)?.len(), 1);
        }
        fs::remove_dir_all(dir)?;
        Ok(())
    }
    fn fixture_state(path: &Path) -> Arc<AppState> {
        let args = std::collections::HashMap::from([
            ("BMDB".into(), path.to_string_lossy().into_owned()),
            ("BMUIPASS".into(), "backup-fixture-pass".into()),
        ]);
        AppState::new(crate::config::Config::from_map(&args).unwrap()).unwrap()
    }

    #[test]
    fn copy_requires_optional_source_schema_and_columns() -> ResultBox<()> {
        let dir = std::env::temp_dir().join(format!("lv58-optional-{}", crate::auth::new_token()?));
        fs::create_dir(&dir)?;
        let db = dir.join("data.sqlite");
        let state = fixture_state(&db);
        {
            let conn = state.db.lock_conn();
            conn.execute_batch("CREATE TABLE lazy_fixture(id INTEGER, ledger TEXT)")?;
        }
        write_copy(&db, "manual-1.sqlite", false)?;
        let saved = directory(&db).join("manual-1.sqlite");
        let inventory = schema(&state.db.lock_conn())?;
        assert!(validate_copy_against(&saved, false, Some(&inventory))?);
        {
            let conn = Connection::open(&saved)?;
            conn.execute_batch("DROP TABLE lazy_fixture; CREATE TABLE lazy_fixture(id INTEGER)")?;
        }
        assert!(!validate_copy_against(&saved, false, Some(&inventory))?);
        Connection::open(&saved)?.execute_batch("DROP TABLE lazy_fixture")?;
        assert!(!validate_copy_against(&saved, false, Some(&inventory))?);
        Connection::open(&saved)?
            .execute_batch("UPDATE settings SET value='invalid' WHERE key='ui_password_hash'")?;
        assert!(!validate_copy(&saved, false)?);
        drop(state);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn historical_upgrade_validation_does_not_relax_current_snapshots() -> ResultBox<()> {
        let dir =
            std::env::temp_dir().join(format!("lv58-historical-{}", crate::auth::new_token()?));
        fs::create_dir(&dir)?;
        let path = dir.join("old.sqlite");
        drop(fixture_state(&path));
        let conn = Connection::open(&path)?;
        conn.execute_batch(
            "PRAGMA user_version=2; DROP TABLE sms_inbox; DROP TABLE sms_sent;
            DROP TABLE push_events; DROP TABLE call_records;",
        )?;
        // Older versions genuinely predate the SMS/push schema, but their
        // upgrade copy must not be considered a current operational snapshot.
        assert!(validate_copy(&path, true)?);
        assert!(!validate_copy(&path, false)?);
        write_upgrade_copy(&path, "upgrade-test.sqlite", "upgrade-test.part")?;
        let old = directory(&path).join("upgrade-test.sqlite");
        assert!(validate_copy(&old, true)?);
        assert!(!validate_copy(&old, false)?);
        // A version that already promised those tables cannot omit them.
        conn.execute_batch("PRAGMA user_version=4;")?;
        assert!(!validate_copy(&path, true)?);
        // The v0 migration supported settings-bearing devices with missing
        // optional device metadata. Preserve that valid upgrade path.
        conn.execute_batch(
            "PRAGMA user_version=0; DROP TABLE devices;
            CREATE TABLE devices(id INTEGER PRIMARY KEY, ip TEXT UNIQUE);
            INSERT INTO devices(id,ip) VALUES(42,'192.0.2.1');",
        )?;
        assert!(validate_copy(&path, true)?);
        assert!(!validate_copy(&path, false)?);
        drop(conn);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn online_wal_and_pruning() -> ResultBox<()> {
        let root = std::env::temp_dir().join(format!("lv55-{}-{}", std::process::id(), now_ts()));
        fs::create_dir(&root)?;
        let db = root.join("demo.db");
        drop(fixture_state(&db));
        let conn = Connection::open(&db)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; INSERT INTO settings(key,value) VALUES('sentinel','42');",
        )?;
        let p = Policy { hours: 6, keep: 1 };
        create(&db, false, p, 100)?;
        assert!(create(&db, true, p, 101)?);
        assert!(!create(&db, true, p, 102)?);
        let dir = directory(&db);
        assert_eq!(status(&dir.join("manual-100.sqlite")), Health::Verified);
        assert_eq!(status(&dir.join("auto-101.sqlite")), Health::Verified);
        // Invalid snapshots must neither suppress recovery nor replace healthy copies.
        let keep_two = Policy { hours: 6, keep: 2 };
        fs::write(dir.join("auto-104.sqlite"), [])?;
        assert!(create(&db, true, keep_two, 105)?);
        assert!(dir.join("auto-101.sqlite").exists());
        assert!(!create(&db, true, keep_two, 106)?);
        fs::write(dir.join("auto-105.sqlite"), b"malformed")?;
        assert!(create(&db, true, keep_two, 107)?);
        assert!(dir.join("auto-101.sqlite").exists());
        // A new candidate that fails validation must leave prior recoverable
        // copies in place and leave no incomplete artifact behind.
        let inbox_schema: String = conn.query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='sms_inbox'",
            [],
            |r| r.get(0),
        )?;
        conn.execute_batch("DROP TABLE sms_inbox;")?;
        assert!(create(&db, true, p, 30101).is_err());
        assert!(dir.join("auto-107.sqlite").is_file());
        assert!(dir.join("auto-101.sqlite").is_file());
        assert!(!dir.join("auto-30101.sqlite.part").exists());
        assert!(!dir.join("auto-30101.sqlite").exists());
        conn.execute_batch(&inbox_schema)?;
        create(&db, true, p, 30101)?;
        assert_eq!(list(&dir)?.len(), 2);
        assert!(!dir.join("auto-101.sqlite").exists());
        for name in ["manual-100.sqlite", "auto-30101.sqlite"] {
            assert_eq!(
                Connection::open(dir.join(name))?.query_row(
                    "SELECT value FROM settings WHERE key='sentinel'",
                    [],
                    |r| r.get::<_, String>(0)
                )?,
                "42"
            );
        }
        drop(conn);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
