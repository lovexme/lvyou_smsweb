//! 服务启动时在任何迁移和保留期清理之前保护旧库。
//! 版本记录跟随 SQLite 数据卷，独立于容器 ID 和 devices 的 user_version。
use crate::{auth, config::Config, db::Db, setup, snapshots, AppState};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use std::{
    fs,
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

const KEY: &str = "lvyou_service_version";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const HINT: &str =
    "请核对原数据卷、BMDB、可用空间和读写权限（镜像默认 UID/GID 1000:1000），保留旧库与备份";
type ResultBox<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(crate) fn require_db(value: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Ok(true),
        "" | "0" | "false" | "off" | "no" => Ok(false),
        _ => Err("BMREQUIREDB 须为 0 或 1，升级时可设为 1 以拒绝空卷".to_string()),
    }
}

/// 半版本比较用：解析 `major.minor.patch`；非法（缺段/非数字/多余段）返回 None。
fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut parts = v.trim().split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// 取版本记录对应的创建者版本：兼容未完成升级标记 `pending:<ver>:<stamp>`。
fn recorded_version(raw: &str) -> &str {
    match raw.strip_prefix("pending:") {
        Some(rest) => rest.split(':').next().unwrap_or(""),
        None => raw,
    }
}

fn prefix() -> String {
    format!("upgrade-{VERSION}-")
}

/// 仅供已登录用户查看本版升级备份是否存在，不能代替完整性校验。
pub fn has_upgrade_backup(db_path: &Path) -> Option<bool> {
    let dir = snapshots::directory(db_path);
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(false),
        Err(_) => return None,
    };
    let prefix = prefix();
    for entry in entries {
        let entry = entry.ok()?;
        if entry
            .file_name()
            .to_string_lossy()
            .strip_prefix(&prefix)
            .and_then(|s| s.strip_suffix(".sqlite"))
            .and_then(|s| s.parse::<u128>().ok())
            .is_some()
            && entry.file_type().ok()?.is_file()
            && entry.metadata().ok()?.len() > 0
        {
            return Some(true);
        }
    }
    Some(false)
}

// 旧设备库可能早于面板登录表。只识别已支持的设备结构，避免接管其他应用的 SQLite 文件。
pub(crate) fn is_legacy_device_db(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM sqlite_master WHERE name='settings')
          AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='devices')
          AND (SELECT count(*) FROM pragma_table_info('devices')
            WHERE lower(name) IN ('id','devid','ip','grp','user','passwd','sim1number','sim2number','lastseen'))=9",
        [], |r| r.get(0),
    )
}

// 用主连接保留写锁，阻止复制过程中其他写入。VACUUM INTO 通过独立只读
// 连接复制已提交的数据（包括 WAL），不在正在运行的事务上执行 VACUUM。
fn prepare(conn: &mut Connection, config: &Config, require: bool) -> ResultBox<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (tables, recognized): (i64, i64) = tx.query_row(
        "SELECT count(*), count(CASE WHEN name IN ('devices','settings') THEN 1 END)
         FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if tables == 0 {
        if require {
            return Err("BMREQUIREDB=1，指定的数据库为空，已停止初始化".into());
        }
        if setup::needs_code(config) {
            // 只在确认空库的写事务中留下可恢复标记。迁移中断也不会把旧库当作新安装。
            tx.execute(
                "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
                [],
            )?;
            tx.execute(
                "INSERT INTO settings(key,value) VALUES(?1,?2)",
                [setup::KEY, if config.setup_code_required { "pending" } else if config.setup_lan_only { setup::LAN } else { setup::OPEN }],
            )?;
            tx.commit()?;
        } else {
            config.validate_initial_password()?;
        }
        return Ok(());
    }
    if setup::pending(&tx)? {
        if require {
            return Err("BMREQUIREDB=1，未找到原面板登录配置，已停止初始化".into());
        }
        if !setup::needs_code(config) {
            config.validate_initial_password()?;
        }
        return Ok(());
    }
    let legacy = recognized == 1 && is_legacy_device_db(&tx)?;
    if recognized != 2 && !legacy {
        return Err("无法识别绿邮数据表，已停止自动迁移".into());
    }
    let stored_hash: Option<String> = if legacy {
        None
    } else {
        tx.query_row(
            "SELECT value FROM settings WHERE key=?1",
            [auth::SETTING_PASSWORD_HASH],
            |row| row.get(0),
        ).optional()?
    };
    let initialized = stored_hash.as_deref().is_some_and(|hash| !hash.is_empty());
    if let Some(hash) = stored_hash.as_deref().filter(|h| !h.is_empty()) {
        use argon2::password_hash::PasswordHash;
        let usable = PasswordHash::new(hash).ok().is_some_and(|parsed| {
            matches!(parsed.algorithm.as_str(), "argon2id" | "argon2i" | "argon2d")
                && matches!(parsed.version, None | Some(16 | 19))
                && parsed.salt.is_some()
                && parsed.hash.is_some()
                && argon2::Params::try_from(&parsed).is_ok()
        });
        if !usable {
            return Err("原面板登录口令哈希无效，已停止启动；请保留原库并核对升级前备份".into());
        }
    }
    if !initialized {
        if require {
            return Err("BMREQUIREDB=1，未找到原面板登录配置，已停止初始化".into());
        }
        config.validate_initial_password()?;
    }
    let previous: Option<String> = if legacy {
        None
    } else {
        tx.query_row("SELECT value FROM settings WHERE key=?1", [KEY], |r| {
            r.get(0)
        })
        .optional()?
    };
    // 降级守卫：库记录由更高版本创建/升级时拒绝打开，避免旧程序覆盖版本号后继续迁移。
    // 版本号非法（如历史自由文本）时跳过守卫，不额外报错。
    if let Some(stored) = previous.as_deref().map(recorded_version) {
        if let (Some(stored_ver), Some(current_ver)) =
            (parse_version(stored), parse_version(VERSION))
        {
            if stored_ver > current_ver {
                return Err(format!(
                    "数据库由更高版本 {stored} 创建/升级，当前程序 {VERSION} 不支持降级打开；请使用原版本或恢复升级前备份"
                )
                .into());
            }
        }
    }
    if previous.as_deref() == Some(VERSION) {
        return Ok(());
    }
    let dir = snapshots::directory(&config.db_path);
    if dir.try_exists()? && !fs::symlink_metadata(&dir)?.is_dir() {
        return Err("备份目录无效，请检查数据卷内的 .backups 目录".into());
    }
    // 若备份已落盘但之后的迁移失败，重启须复核并复用原件。
    // 只从库中读数字编号，不将库中字符串作为路径使用。
    let pending = format!("pending:{VERSION}:");
    if let Some(raw) = previous.as_deref().and_then(|s| s.strip_prefix(&pending)) {
        let stamp = raw.parse::<u128>().map_err(|_| "升级备份编号无效")?;
        let saved = dir.join(format!("{}{stamp}.sqlite", prefix()));
        if !saved.try_exists()?
            || !fs::symlink_metadata(&saved)?.is_file()
            || !snapshots::validate_copy(&saved, true)?
        {
            return Err("上一次升级的保护备份缺失或校验失败，已停止迁移".into());
        }
        eprintln!("复用上次升级前备份 {}", saved.display());
        return Ok(());
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let name = format!("{}{stamp}.sqlite", prefix());
    let part_name = format!("{}work.sqlite.part", prefix());
    snapshots::write_upgrade_copy(&config.db_path, &name, &part_name).map_err(|e| {
        format!("创建升级保护副本失败: {e}。如有未关联的完整升级副本，请先核验并移到独立磁盘腾出空间；程序不会自动删除完整副本")
    })?;
    if legacy {
        // 先保存原样的旧库，再在同一事务中建立升级标记。
        tx.execute(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
            [],
        )?;
    }
    tx.execute(
        "INSERT INTO settings(key,value) VALUES(?1,?2)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [KEY, &format!("{pending}{stamp}")],
    )?;
    tx.commit()?;
    eprintln!("已校验升级前备份 {}", dir.join(name).display());
    Ok(())
}

/// 在 IPv4 端口绑定成功后由正式服务入口调用，禁止在启动失败后改用空库。
pub fn start(config: Config) -> Result<Arc<AppState>, String> {
    let require = config.require_existing_db;
    start_checked(config, require)
}

fn start_checked(config: Config, require: bool) -> Result<Arc<AppState>, String> {
    let db = Db::open_checked(&config.db_path, require, |conn| {
        prepare(conn, &config, require).map_err(|e| format!("升级前检查失败: {e}。{HINT}"))
    })?;
    let state = AppState::with_db(config, db)?;
    // 启动初始化全部成功后才写入完成标记。同版本重启不复制、不重复写标记。
    if state.db.get_setting(KEY)?.as_deref() != Some(VERSION) {
        state
            .db
            .set_setting(KEY, VERSION)
            .map_err(|_| format!("升级版本记录写入失败。{HINT}"))?;
    }
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::HashMap, path::PathBuf};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("lvyou-upgrade-{}", auth::new_token().unwrap()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
        fn config(&self) -> Config {
            Config::from_map(&HashMap::from([
                (
                    "BMDB".into(),
                    self.0.join("data.db").to_string_lossy().into_owned(),
                ),
                ("BMUIPASS".into(), "test-fixture-upgrade".into()),
            ]))
            .unwrap()
        }
        fn copies(&self) -> Vec<PathBuf> {
            fs::read_dir(self.0.join("data.db.backups"))
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|e| e == "sqlite"))
                .collect()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn required_volume_refuses_missing_empty_and_unrelated_databases() {
        assert!(require_db("YES").unwrap());
        assert!(!require_db("0").unwrap());
        assert!(require_db("invalid").is_err());
        let f = Fixture::new();
        let path = f.config().db_path;
        assert!(start_checked(f.config(), true)
            .err()
            .unwrap()
            .contains("BMREQUIREDB"));
        assert!(!path.exists());
        fs::write(&path, []).unwrap();
        assert!(start_checked(f.config(), true).is_err());
        assert_eq!(fs::metadata(&path).unwrap().len(), 0);
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE unrelated(id INTEGER); INSERT INTO unrelated VALUES(12);")
            .unwrap();
        assert!(start_checked(f.config(), true).is_err());
        assert!(start_checked(f.config(), false).is_err());
        assert_eq!(
            db.query_row("SELECT id FROM unrelated", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            12
        );
        assert!(!snapshots::directory(&path).exists());
    }

    #[test]
    fn historical_device_only_db_is_saved_before_creating_settings() {
        let f = Fixture::new();
        let path = f.config().db_path;
        let original = Connection::open(&path).unwrap();
        original.execute_batch("CREATE TABLE devices (
            id INTEGER PRIMARY KEY, devId TEXT UNIQUE, grp TEXT DEFAULT 'auto', ip TEXT NOT NULL UNIQUE,
            mac TEXT UNIQUE, user TEXT DEFAULT '', passwd TEXT DEFAULT '', status TEXT DEFAULT 'unknown',
            lastSeen INTEGER DEFAULT 0, sim1number TEXT DEFAULT '', sim1operator TEXT DEFAULT '',
            sim1signal INTEGER DEFAULT 0, sim2number TEXT DEFAULT '', sim2operator TEXT DEFAULT '',
            sim2signal INTEGER DEFAULT 0, token TEXT DEFAULT '', firmware_version TEXT DEFAULT '',
            alias TEXT DEFAULT '', created TEXT DEFAULT '');
            INSERT INTO devices(devId,ip) VALUES('old-fixture','192.168.1.20');").unwrap();
        drop(original);
        assert!(start_checked(f.config(), true).is_err());
        let state = start_checked(f.config(), false).unwrap();
        assert_eq!(
            state.db.get_device(1).unwrap().unwrap().dev_id,
            "old-fixture"
        );
        drop(state);
        drop(start_checked(f.config(), true).unwrap());
        let copies = f.copies();
        assert_eq!(copies.len(), 1);
        let backup = Connection::open(&copies[0]).unwrap();
        assert!(is_legacy_device_db(&backup).unwrap());
        assert!(snapshots::validate_copy(&copies[0], true).unwrap());
        assert!(!snapshots::validate_copy(&copies[0], false).unwrap());
    }

    #[test]
    fn install_and_same_version_restarts_never_backup() {
        let f = Fixture::new();
        let mut config = f.config();
        let state = start_checked(config.clone(), false).unwrap();
        assert_eq!(state.db.get_setting(KEY).unwrap().as_deref(), Some(VERSION));
        drop(state);
        config.ui_pass.clear();
        drop(start_checked(config.clone(), true).unwrap());
        assert_eq!(has_upgrade_backup(&config.db_path), Some(false));
        assert!(!snapshots::directory(&config.db_path).exists());
    }

    #[test]
    fn upgrade_captures_committed_wal_before_migration_and_only_once() {
        let f = Fixture::new();
        let config = f.config();
        // The original service did not yet record its version.
        drop(AppState::new(config.clone()).unwrap());
        let writer = Connection::open(&config.db_path).unwrap();
        writer
            .execute_batch(
                "PRAGMA wal_autocheckpoint=0; PRAGMA wal_checkpoint(TRUNCATE);
                INSERT INTO settings(key,value) VALUES('sentinel','in-wal');
                PRAGMA user_version=3;",
            )
            .unwrap();
        assert!(fs::metadata(f.0.join("data.db-wal")).unwrap().len() > 0);
        let state = start_checked(config.clone(), true).unwrap();
        assert_eq!(
            state.db.get_setting("sentinel").unwrap().as_deref(),
            Some("in-wal")
        );
        drop(state);
        drop(writer);
        assert_eq!(has_upgrade_backup(&config.db_path), Some(true));
        let copies = f.copies();
        assert_eq!(copies.len(), 1);
        let saved = &copies[0];
        assert!(snapshots::validate_copy(saved, false).unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(saved).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(saved.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
        let backup = Connection::open(saved).unwrap();
        assert_eq!(
            backup
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            3
        );
        assert_eq!(
            backup
                .query_row("SELECT value FROM settings WHERE key='sentinel'", [], |r| r
                    .get::<_, String>(0))
                .unwrap(),
            "in-wal"
        );
        assert_eq!(
            backup
                .query_row("SELECT count(*) FROM settings WHERE key=?1", [KEY], |r| r
                    .get::<_, i64>(
                    0
                ))
                .unwrap(),
            0
        );
        drop(backup);
        drop(start_checked(config, true).unwrap());
        assert_eq!(f.copies(), copies);
    }

    #[test]
    fn malformed_existing_hash_stops_before_backup_and_does_not_reset() {
        let f = Fixture::new();
        let cfg = f.config();
        let state = AppState::new(cfg.clone()).unwrap();
        state.db.set_setting(auth::SETTING_PASSWORD_HASH, "truncated-fixture").unwrap();
        drop(state);
        for require in [true, false] {
            let error = start_checked(cfg.clone(), require).err().unwrap();
            assert!(error.contains("口令哈希无效"));
            assert!(!error.contains("truncated-fixture"));
        }
        assert!(!snapshots::directory(&cfg.db_path).exists());
        let old = Db::open(&cfg.db_path).unwrap();
        assert_eq!(old.get_setting(auth::SETTING_PASSWORD_HASH).unwrap().as_deref(), Some("truncated-fixture"));
    }

    #[test]
    fn upgrade_restarts_interrupted_work_without_removing_complete_orphan() {
        let f = Fixture::new();
        let cfg = f.config();
        drop(AppState::new(cfg.clone()).unwrap());
        let archived = format!("{}1.sqlite", prefix());
        snapshots::write_copy(&cfg.db_path, &archived, false).unwrap();
        let dir = snapshots::directory(&cfg.db_path);
        let old_copy = fs::read(dir.join(&archived)).unwrap();
        let part = dir.join(format!("{}work.sqlite.part", prefix()));
        fs::write(&part, b"interrupted synthetic copy").unwrap();
        drop(start_checked(cfg, true).unwrap());
        assert!(!part.exists());
        assert_eq!(fs::read(dir.join(archived)).unwrap(), old_copy);
        assert_eq!(f.copies().len(), 2);
    }

    #[test]
    fn failed_backup_blocks_migration_and_verified_pending_copy_survives_retry() {
        let f = Fixture::new();
        let cfg = f.config();
        drop(AppState::new(cfg.clone()).unwrap());
        let mut db = Connection::open(&cfg.db_path).unwrap();
        db.execute_batch("PRAGMA user_version=3").unwrap();
        let dir = snapshots::directory(&cfg.db_path);
        fs::write(&dir, b"unrelated").unwrap();
        let error = start_checked(cfg.clone(), true).err().unwrap();
        assert!(!error.contains(&cfg.ui_pass));
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            3
        );
        assert_eq!(fs::read(&dir).unwrap(), b"unrelated");
        fs::remove_file(dir).unwrap();
        // Simulate interruption after the backup and before schema migration.
        prepare(&mut db, &cfg, true).unwrap();
        drop(db);
        let copies = f.copies();
        assert_eq!(copies.len(), 1);
        let bytes = fs::read(&copies[0]).unwrap();
        fs::write(&copies[0], b"corrupted").unwrap();
        assert!(start_checked(cfg.clone(), true).is_err());
        assert_eq!(f.copies(), copies);
        fs::write(&copies[0], bytes).unwrap();
        drop(start_checked(cfg, true).unwrap());
        assert_eq!(f.copies(), copies);
    }

    #[test]
    fn refuses_database_created_by_newer_version() {
        for stored in ["99.0.0", "pending:99.0.0:123"] {
            let f = Fixture::new();
            let cfg = f.config();
            let state = AppState::new(cfg.clone()).unwrap();
            state.db.set_setting(KEY, stored).unwrap();
            drop(state);
            let error = start_checked(cfg.clone(), true).err().unwrap();
            assert!(error.contains("不支持降级打开"), "{stored}: {error}");
            assert!(error.contains("99.0.0"), "{stored}: {error}");
            // 拒绝发生在创建备份与覆盖版本记录之前。
            assert!(!snapshots::directory(&cfg.db_path).exists());
            let db = Db::open(&cfg.db_path).unwrap();
            assert_eq!(db.get_setting(KEY).unwrap().as_deref(), Some(stored));
        }
    }
}
