//! SQLite online snapshots. Manual copies are never pruned by the scheduler.
use crate::{
    db::now_ts,
    error::{ApiError, ApiResult},
    AppState,
};
use axum::{extract::State, Json};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{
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
fn policy(s: &AppState) -> ResultBox<Policy> {
    match s.db.get_setting(KEY)? {
        Some(p) => Ok(serde_json::from_str(&p)?),
        None => Ok(Policy { hours: 0, keep: 7 }),
    }
}
fn directory(db: &Path) -> PathBuf {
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
// A zero-byte file is accepted by SQLite as an empty database and passes
// quick_check. Require application tables as well. Cache only an unchanged
// file during the current process to avoid rereading a large backup each minute.
#[derive(Default)]
struct Verified(Option<(PathBuf, u64, std::time::SystemTime)>);

impl Verified {
    fn check(&mut self, path: &Path) -> ResultBox<()> {
        let metadata = fs::metadata(path)?;
        let stamp = metadata
            .modified()
            .ok()
            .map(|t| (path.to_owned(), metadata.len(), t));
        if stamp.is_some() && self.0 == stamp {
            return Ok(());
        }
        let check = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let tables: i64 = check.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('settings','devices')",
            [], |r|r.get(0))?;
        if tables != 2
            || check.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? != "ok"
        {
            return Err("备份校验失败".into());
        }
        self.0 = stamp;
        Ok(())
    }
}

// true only when a new, validated snapshot was actually created.
fn create(db: &Path, auto: bool, p: Policy, ts: i64, cache: &mut Verified) -> ResultBox<bool> {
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
                match cache.check(&dir.join(&name)) {
                    Ok(()) => return Ok(false),
                    Err(e) => eprintln!("自动备份 {name} 不可用，准备重新备份: {e}"),
                }
            }
        }
    }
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
    let name = format!("{}-{ts}.sqlite", if auto { "auto" } else { "manual" });
    let dest = dir.join(&name);
    if dest.try_exists()? {
        return Err("本秒已生成备份".into());
    }
    let part = dir.join(format!("{name}.part"));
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
        source.execute("VACUUM INTO ?1", [part.to_str().ok_or("无法识别备份路径")?])?;
        drop(source);
        file.sync_all()?;
        drop(file);
        Verified::default().check(&part)?;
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
            } else if Verified::default().check(&path).is_ok() {
                kept += 1;
            }
        }
    }
    Ok(true)
}
fn failure(e: impl std::fmt::Display) -> ApiError {
    eprintln!("数据库备份任务出错 {e}");
    ApiError::internal("备份操作未完成，请检查磁盘空间、目录权限和服务日志")
}
async fn report(s: Arc<AppState>, manual: bool) -> ApiResult<Json<Value>> {
    tokio::task::spawn_blocking(move||{
        let path=&s.config.db_path;
        let dir=directory(path);
        let p=policy(&s).map_err(failure)?;
        if manual{
            let _guard=LOCK.try_lock().map_err(|_|ApiError::new(axum::http::StatusCode::CONFLICT,"备份正在进行"))?;
            create(path,false,p,now_ts(),&mut Verified::default()).map_err(failure)?;
        }
        let rows=list(&dir).map_err(failure)?;
        let items:Vec<_>=rows.iter().take(100).map(|(ts,auto,size,name)|json!({"ts":ts,"auto":auto,"size":size,"name":name})).collect();
        Ok(Json(json!({"policy":p,"items":items,"total":rows.len(),"directory":dir,"last_error":s.db.get_setting("snapshot_error_v55").unwrap_or_default()})))
    }).await.map_err(failure)?
}
pub async fn index(State(s): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    report(s, false).await
}
pub async fn manual(State(s): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    report(s, true).await
}
pub async fn save(State(s): State<Arc<AppState>>, Json(p): Json<Policy>) -> ApiResult<Json<Value>> {
    if !matches!(p.hours, 0 | 6 | 12 | 24 | 168) || !(1..=90).contains(&p.keep) {
        return Err(ApiError::bad_request("备份周期或份数不正确"));
    }
    s.db.set_setting(KEY, &serde_json::to_string(&p).map_err(failure)?)
        .map_err(failure)?;
    report(s, false).await
}
pub fn start(s: Arc<AppState>) {
    tokio::spawn(async move {
        let cache = Arc::new(Mutex::new(Verified::default()));
        loop {
            let cache = cache.clone();
            let state = s.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let Ok(_guard) = LOCK.try_lock() else { return };
                let mut verified = cache.lock().unwrap_or_else(|e| e.into_inner());
                match policy(&state)
                    .and_then(|p| create(&state.config.db_path, true, p, now_ts(), &mut verified))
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
    #[test]
    fn online_wal_and_pruning() -> ResultBox<()> {
        let root = std::env::temp_dir().join(format!("lv55-{}-{}", std::process::id(), now_ts()));
        fs::create_dir(&root)?;
        let db = root.join("demo.db");
        let conn = Connection::open(&db)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE settings(x); CREATE TABLE devices(id); INSERT INTO settings VALUES(42);",
        )?;
        let p = Policy { hours: 6, keep: 1 };
        let mut cache = Verified::default();
        create(&db, false, p, 100, &mut cache)?;
        assert!(create(&db, true, p, 101, &mut cache)?);
        assert!(!create(&db, true, p, 102, &mut cache)?);
        let dir = directory(&db);
        assert!(dir.join("auto-101.sqlite").exists());
        // Invalid snapshots must neither suppress recovery nor replace healthy copies.
        let keep_two = Policy { hours: 6, keep: 2 };
        fs::write(dir.join("auto-104.sqlite"), [])?;
        assert!(create(&db, true, keep_two, 105, &mut cache)?);
        assert!(dir.join("auto-101.sqlite").exists());
        assert!(!create(&db, true, keep_two, 106, &mut cache)?);
        fs::write(dir.join("auto-105.sqlite"), b"malformed")?;
        assert!(create(&db, true, keep_two, 107, &mut cache)?);
        assert!(dir.join("auto-101.sqlite").exists());
        // A new candidate that fails validation must leave prior recoverable
        // copies in place and leave no incomplete artifact behind.
        conn.execute_batch("DROP TABLE devices;")?;
        assert!(create(&db, true, p, 30101, &mut cache).is_err());
        assert!(dir.join("auto-107.sqlite").is_file());
        assert!(dir.join("auto-101.sqlite").is_file());
        assert!(!dir.join("auto-30101.sqlite.part").exists());
        assert!(!dir.join("auto-30101.sqlite").exists());
        conn.execute_batch("CREATE TABLE devices(id);")?;
        create(&db, true, p, 30101, &mut cache)?;
        assert_eq!(list(&dir)?.len(), 2);
        assert!(!dir.join("auto-101.sqlite").exists());
        for name in ["manual-100.sqlite", "auto-30101.sqlite"] {
            assert_eq!(
                Connection::open(dir.join(name))?
                    .query_row("SELECT x FROM settings", [], |r| r.get::<_, i64>(0))?,
                42
            );
        }
        drop(conn);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
