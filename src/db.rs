//! SQLite 初始化（rusqlite bundled，无需系统 sqlite）：WAL + busy_timeout
//! 与原版 db.py 一致。单连接 Mutex + 请求路径短事务；阶段0并发量下足够，
//! 后续批量/扫描阶段再评估连接池或 spawn_blocking 分池。
//!
//! 表：
//! - `sessions`：登录会话。只存 token 的 SHA-256 哈希（原版 auth_tokens
//!   明文存 token，P1；此处刻意偏离，旧 cookie 切换后失效需重登）。
//! - `settings`：键值设置，存 UI 口令 argon2 哈希与 CSRF 密钥，
//!   使改密真正生效且重启后不被旧 env 覆盖（原版 P0-3）。
//! - `devices` / `rate_events`：按原版 schema 预建，为后续阶段接管现有
//!   data.db 留兼容面。阶段1：devices 增 `port` 列（幂等迁移，默认 80，
//!   供 mock/非标准端口设备；原版无此列，旧库打开自动补）。
//! - v5.1.1 逐版本迁移（PRAGMA user_version，见 migrate_devices）：
//!   v0->v1 补齐原版 19 列 + port（更早库缺 signal/firmware 等列
//!   也能升级）；v1->v2 增 instance_id（不可复用登记标识，存量行
//!   逐行补齐互不相同）/sim 状态/PLMN/model/current_wifi/wifi_signal。
//!   每步幂等：重复打开不丢数据、不换已有 instance_id。
//! - `audit_log`（阶段1新增）：写操作与 http-log 读取审计。
//!   detail 必须脱敏：不记密码/token/短信内容（调用方负责，见 devices.rs
//!   模块头凭据约束；本层再做长度截断兜底）。
//!
//! 凭据安全：devices.passwd/token 现阶段兼容原版明文列（Digest 需明文），
//! DB 文件 0600 兜底，加密落库待定；API 永不返回这两列（devices.rs）。
//! 扫描落库必须存探测成功的凭据，修原版写死默认（F-04，扫描后续阶段）。

use crate::devices::{split_hw_ver, DeviceRecord, NewDevice, StatUpdate, ONLINE_WINDOW_SECS};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Db(pub Mutex<Connection>);

pub fn now_ts() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 当前 devices schema 版本（PRAGMA user_version）。
/// 迁移顺序（只前进、每步幂等、重复打开无副作用）：
/// - v0（原版及更早，无版本标记）：可能缺 port，甚至缺
///   sim 信号/固件等列；
/// - v0->v1：补齐原版 19 列 + port（缺哪列补哪列，默认值：
///   文本 ''、信号 0、port 80、grp 'auto'、status 'unknown'），
///   port 空/0 回填 80；
/// - v1->v2：增 instance_id/sim1_status/sim2_status/sim1_plmn/
///   sim2_plmn/model/current_wifi/wifi_signal（默认 ''/0），
///   存量行 instance_id 逐行补齐且互不相同（空/重复者重生成，
///   已有唯一值不动），建部分唯一索引防重复；
/// - v2->v3（v1.2 A路）：devices 增 last_seen_source（最近接触
///   来源 heartbeat/probe/scan，默认 ''）/last_heartbeat_ts（最近
///   998/100 心跳，默认 0）；建 push_events/sms_inbox/sms_sent/
///   call_records 四表 + 索引（ensure_push_schema，IF NOT EXISTS）。
/// - v3->v4（v5.2.1 A路 P1-7/P0-2）：devices 主键改 AUTOINCREMENT
///   （重建表，保全部列/数据/唯一约束；sqlite_sequence 抬到
///   devices 与各历史表 device_id 的最大值之上，删设备后 id
///   永不复用，历史行不串台）；增 identity_unconfirmed 列
///   （扫描 ip 匹配无 devId/MAC 佐证时置 1，见 scan_routes）。
/// - user_version 置 4。高于 4 的库（未来版本降级打开）直接拒绝，
///   避免旧程序在未知 schema 上继续迁移后覆盖版本号。
pub const SCHEMA_VERSION: i64 = 4;

/// v5.2.1（P1-2）全进程共享 per-device 串行锁注册表：配置写入/
/// 转发（config_routes）、扫描落库与删除（scan_routes）共用同一把
/// 锁，身份核对->下发与身份轮换/删除互斥，关预览 TOCTOU 窗口。
/// 其它写路径（comm_routes WiFi/短信等）应接同一注册表（协调者
/// 接线清单）。进程内锁（单实例部署前提，与 DB Mutex 一致）。
pub fn device_write_lock(device_id: i64) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    use std::collections::HashMap;
    use std::sync::OnceLock;
    static LOCKS: OnceLock<Mutex<HashMap<i64, std::sync::Arc<tokio::sync::Mutex<()>>>>> =
        OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(device_id)
        .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

static INSTANCE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 生成不可复用的设备登记实例标识：时间 + 进程内单调序号 +
/// 128 位随机（OsRng）。不依赖整数主键，删除后重新登记必为新值；
/// 随机源异常时序号+时间仍保证本进程内不重复，落库另有唯一索引兜底。
pub fn new_instance_id() -> String {
    use rand_core::RngCore;
    let seq = INSTANCE_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut buf = [0u8; 16];
    rand_core::OsRng.fill_bytes(&mut buf);
    let rand_hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    format!("inst-{:x}-{seq:x}-{rand_hex}", now_ts())
}

fn table_columns(conn: &Connection, table: &str) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| e.to_string())?;
    let cols = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for c in cols {
        out.push(c.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

fn ensure_columns(conn: &Connection, table: &str, wanted: &[(&str, &str)]) -> Result<(), String> {
    let existing = table_columns(conn, table)?;
    if existing.is_empty() {
        return Ok(()); // 表不存在（由建表方负责），此处不越界建表
    }
    for (name, decl) in wanted {
        if existing.iter().any(|c| c == name) {
            continue;
        }
        match conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {name} {decl}"), []) {
            Ok(_) => {}
            Err(e) if e.to_string().contains("duplicate column") => {}
            Err(e) => return Err(format!("{table} 增 {name} 列迁移失败: {e}")),
        }
    }
    Ok(())
}

fn migrate_devices(conn: &Connection) -> Result<(), String> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if version > SCHEMA_VERSION {
        return Err(format!(
            "数据库版本 {version} 高于当前程序支持的 {SCHEMA_VERSION}，请勿用旧版本打开"
        ));
    }
    // v0->v1：原版 19 列 + port。id/ip 为核心列，缺失无法迁移，
    // ensure 只补其余列；真缺 id/ip 时后续查询报错而非静默造数据。
    ensure_columns(
        conn,
        "devices",
        &[
            ("devId", "VARCHAR(128)"),
            ("grp", "VARCHAR(64) DEFAULT 'auto'"),
            ("port", "INTEGER DEFAULT 80"),
            ("mac", "VARCHAR(32)"),
            ("user", "VARCHAR(64) DEFAULT ''"),
            ("passwd", "VARCHAR(64) DEFAULT ''"),
            ("status", "VARCHAR(32) DEFAULT 'unknown'"),
            ("lastSeen", "BIGINT DEFAULT 0"),
            ("sim1number", "VARCHAR(32) DEFAULT ''"),
            ("sim1operator", "VARCHAR(64) DEFAULT ''"),
            ("sim1signal", "INTEGER DEFAULT 0"),
            ("sim2number", "VARCHAR(32) DEFAULT ''"),
            ("sim2operator", "VARCHAR(64) DEFAULT ''"),
            ("sim2signal", "INTEGER DEFAULT 0"),
            ("token", "TEXT DEFAULT ''"),
            ("firmware_version", "VARCHAR(64) DEFAULT ''"),
            ("alias", "VARCHAR(128) DEFAULT ''"),
            ("created", "VARCHAR(32) DEFAULT ''"),
        ],
    )?;
    conn.execute_batch(
        "UPDATE devices SET port=80 WHERE port IS NULL OR port=0;
         UPDATE devices SET grp='auto' WHERE grp IS NULL OR grp='';
         UPDATE devices SET status='unknown' WHERE status IS NULL OR status='';
         UPDATE devices SET lastSeen=0 WHERE lastSeen IS NULL;
         UPDATE devices SET sim1signal=0 WHERE sim1signal IS NULL;
         UPDATE devices SET sim2signal=0 WHERE sim2signal IS NULL;",
    )
    .map_err(|e| format!("devices v1 默认值回填失败: {e}"))?;
    // v1->v2：身份与状态/详情列
    ensure_columns(
        conn,
        "devices",
        &[
            ("instance_id", "TEXT DEFAULT ''"),
            ("sim1_status", "TEXT DEFAULT ''"),
            ("sim2_status", "TEXT DEFAULT ''"),
            ("sim1_plmn", "TEXT DEFAULT ''"),
            ("sim2_plmn", "TEXT DEFAULT ''"),
            ("model", "TEXT DEFAULT ''"),
            ("current_wifi", "TEXT DEFAULT ''"),
            ("wifi_signal", "INTEGER DEFAULT 0"),
        ],
    )?;
    conn.execute(
        "UPDATE devices SET wifi_signal=0 WHERE wifi_signal IS NULL",
        [],
    )
    .map_err(|e| e.to_string())?;
    // 存量 instance_id 补齐：空值逐行生成；重复值保留首行、其余重生成。
    {
        let mut stmt = conn
            .prepare("SELECT id, COALESCE(instance_id,'') FROM devices ORDER BY id ASC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        let mut seen = std::collections::HashSet::new();
        let mut fix: Vec<i64> = Vec::new();
        for row in rows {
            let (id, inst) = row.map_err(|e| e.to_string())?;
            if inst.trim().is_empty() || !seen.insert(inst) {
                fix.push(id);
            }
        }
        drop(stmt);
        for id in fix {
            // 唯一索引尚未建（或已建时新随机值不冲突），直接更新
            conn.execute(
                "UPDATE devices SET instance_id=?2 WHERE id=?1",
                params![id, new_instance_id()],
            )
            .map_err(|e| format!("devices instance_id 回填失败: {e}"))?;
        }
    }
    conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_devices_instance_id          ON devices(instance_id) WHERE instance_id IS NOT NULL AND instance_id<>''",
        [],
    )
    .map_err(|e| format!("devices instance_id 唯一索引失败: {e}"))?;
    // v2->v3：心跳/接触来源列 + 推送四表
    ensure_columns(
        conn,
        "devices",
        &[
            ("last_seen_source", "TEXT DEFAULT ''"),
            ("last_heartbeat_ts", "BIGINT DEFAULT 0"),
        ],
    )?;
    conn.execute_batch(
        "UPDATE devices SET last_seen_source='' WHERE last_seen_source IS NULL;
         UPDATE devices SET last_heartbeat_ts=0 WHERE last_heartbeat_ts IS NULL;",
    )
    .map_err(|e| format!("devices v3 默认值回填失败: {e}"))?;
    ensure_push_schema(conn)?;
    // v3->v4：identity_unconfirmed 列 + devices AUTOINCREMENT 重建
    ensure_columns(
        conn,
        "devices",
        &[("identity_unconfirmed", "INTEGER DEFAULT 0")],
    )?;
    conn.execute(
        "UPDATE devices SET identity_unconfirmed=0 WHERE identity_unconfirmed IS NULL",
        [],
    )
    .map_err(|e| e.to_string())?;
    migrate_devices_autoincrement(conn)?;
    if version < SCHEMA_VERSION {
        conn.execute_batch(&format!("PRAGMA user_version={SCHEMA_VERSION};"))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// v3->v4（P1-7）：devices 改 AUTOINCREMENT。已是 AUTOINCREMENT
/// 时零操作（幂等）；否则单事务重建：已知列用现行完整声明
/// （含 devId/ip/mac UNIQUE），未知附加列按原类型/默认值保留，
/// 数据整表拷贝后换名、重建 instance_id 唯一索引。
/// sqlite_sequence 抬升到 max(devices.id, 各历史表 device_id)
/// 之上：迁移前已删的最大 id 若仍被历史行引用，新设备不得复用。
fn migrate_devices_autoincrement(conn: &Connection) -> Result<(), String> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='devices'",
            [],
            |r| r.get(0),
        )
        .ok();
    let Some(sql) = sql else {
        return Ok(()); // 表不存在由建表方负责
    };
    if sql.to_ascii_uppercase().contains("AUTOINCREMENT") {
        return Ok(());
    }
    // 现有列（name, type, dflt_value SQL 文本）
    let existing: Vec<(String, String, Option<String>)> = {
        let mut stmt = conn
            .prepare("PRAGMA table_info(devices)")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        out
    };
    if !existing.iter().any(|(n, _, _)| n == "id") || !existing.iter().any(|(n, _, _)| n == "ip") {
        return Err("devices 缺 id/ip 核心列，无法迁移 AUTOINCREMENT".to_string());
    }
    const KNOWN: &[(&str, &str)] = &[
        ("id", "INTEGER PRIMARY KEY AUTOINCREMENT"),
        ("devId", "VARCHAR(128) UNIQUE"),
        ("grp", "VARCHAR(64) DEFAULT 'auto'"),
        ("ip", "VARCHAR(45) NOT NULL UNIQUE"),
        ("port", "INTEGER DEFAULT 80"),
        ("mac", "VARCHAR(32) UNIQUE"),
        ("user", "VARCHAR(64) DEFAULT ''"),
        ("passwd", "VARCHAR(64) DEFAULT ''"),
        ("status", "VARCHAR(32) DEFAULT 'unknown'"),
        ("lastSeen", "BIGINT DEFAULT 0"),
        ("sim1number", "VARCHAR(32) DEFAULT ''"),
        ("sim1operator", "VARCHAR(64) DEFAULT ''"),
        ("sim1signal", "INTEGER DEFAULT 0"),
        ("sim1_status", "TEXT DEFAULT ''"),
        ("sim1_plmn", "TEXT DEFAULT ''"),
        ("sim2number", "VARCHAR(32) DEFAULT ''"),
        ("sim2operator", "VARCHAR(64) DEFAULT ''"),
        ("sim2signal", "INTEGER DEFAULT 0"),
        ("sim2_status", "TEXT DEFAULT ''"),
        ("sim2_plmn", "TEXT DEFAULT ''"),
        ("token", "TEXT DEFAULT ''"),
        ("model", "TEXT DEFAULT ''"),
        ("firmware_version", "VARCHAR(64) DEFAULT ''"),
        ("current_wifi", "TEXT DEFAULT ''"),
        ("wifi_signal", "INTEGER DEFAULT 0"),
        ("instance_id", "TEXT DEFAULT ''"),
        ("last_seen_source", "TEXT DEFAULT ''"),
        ("last_heartbeat_ts", "BIGINT DEFAULT 0"),
        ("identity_unconfirmed", "INTEGER DEFAULT 0"),
        ("alias", "VARCHAR(128) DEFAULT ''"),
        ("created", "VARCHAR(32) DEFAULT ''"),
    ];
    let quote = |n: &str| format!("\"{}\"", n.replace('"', "\"\""));
    let mut decls: Vec<String> = Vec::new();
    let mut copy_cols: Vec<String> = Vec::new();
    for (name, decl) in KNOWN {
        decls.push(format!("{} {decl}", quote(name)));
        if existing.iter().any(|(n, _, _)| n == name) {
            copy_cols.push(quote(name));
        }
    }
    for (name, ty, dflt) in &existing {
        if KNOWN.iter().any(|(n, _)| n == name) {
            continue;
        }
        // 未知附加列：保留类型与默认值（不猜约束，避免迁移失败）
        let ty = if ty.trim().is_empty() {
            "TEXT"
        } else {
            ty.trim()
        };
        let dflt = dflt
            .as_ref()
            .map(|d| format!(" DEFAULT {d}"))
            .unwrap_or_default();
        decls.push(format!("{} {ty}{dflt}", quote(name)));
        copy_cols.push(quote(name));
    }
    let cols = copy_cols.join(",");
    // 历史表 device_id 最大值（表/列不存在则跳过）
    let mut seq_floor: i64 = conn
        .query_row("SELECT COALESCE(MAX(id),0) FROM devices", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    for table in [
        "sms_inbox",
        "sms_sent",
        "call_records",
        "push_events",
        "audit_log",
        "config_snapshots",
    ] {
        let cols_of = table_columns(conn, table)?;
        if cols_of.iter().any(|c| c == "device_id") {
            let m: i64 = conn
                .query_row(
                    &format!("SELECT COALESCE(MAX(device_id),0) FROM {table}"),
                    [],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            seq_floor = seq_floor.max(m);
        }
    }
    let batch = format!(
        "BEGIN IMMEDIATE;
         DROP TABLE IF EXISTS devices_v4_new;
         CREATE TABLE devices_v4_new ({});
         INSERT INTO devices_v4_new ({cols}) SELECT {cols} FROM devices;
         DROP TABLE devices;
         ALTER TABLE devices_v4_new RENAME TO devices;
         CREATE UNIQUE INDEX IF NOT EXISTS idx_devices_instance_id
             ON devices(instance_id)
             WHERE instance_id IS NOT NULL AND instance_id<>'';
         UPDATE sqlite_sequence SET seq=MAX(seq, {seq_floor}) WHERE name='devices';
         INSERT INTO sqlite_sequence(name, seq)
             SELECT 'devices', {seq_floor}
             WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name='devices');
         COMMIT;",
        decls.join(",")
    );
    if let Err(e) = conn.execute_batch(&batch) {
        let _ = conn.execute_batch("ROLLBACK;");
        return Err(format!("devices AUTOINCREMENT 迁移失败: {e}"));
    }
    Ok(())
}

/// v1.2 A路推送四表（冻结 schema，B/C 路共用，勿改列名/语义）：
/// - push_events：除 998/100 心跳外的全部推送事件（含未识别
///   设备 device_id NULL、解析失败 parse_status=unparsed）；
///   dedupe_key UNIQUE 做幂等（501 用 smsMD5 派生，见 push.rs）。
/// - sms_inbox：501 落收件箱（event_id UNIQUE 防重复入箱），
///   B 路 apply_sms_push 写入/维护 is_read。
/// - sms_sent：外发短信台账（request_key UNIQUE 幂等），
///   502/503 经 B 路回填 status/last_event_id。
/// - call_records：通话台账（call_key UNIQUE），601-623/641/642/
///   401/402 经 C 路 apply_call_push 维护 state/时长。
/// 全部 IF NOT EXISTS 幂等；存量表缺列时 ensure_columns 补齐
/// （防半成品库），不删不改已有数据。
fn ensure_push_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS push_events (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             dedupe_key TEXT UNIQUE,
             msg_type INTEGER,
             sub_type INTEGER,
             code INTEGER,
             device_id INTEGER,
             dev_id_text TEXT DEFAULT '',
             instance_id TEXT DEFAULT '',
             slot INTEGER,
             peer TEXT DEFAULT '',
             summary TEXT DEFAULT '',
             raw_json TEXT DEFAULT '',
             parse_status TEXT DEFAULT 'ok',
             source_ip TEXT DEFAULT '',
             received_ts INTEGER DEFAULT 0,
             event_ts INTEGER DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS idx_push_events_received
             ON push_events(received_ts DESC, id DESC);
         CREATE INDEX IF NOT EXISTS idx_push_events_type_received
             ON push_events(msg_type, received_ts DESC);
         CREATE INDEX IF NOT EXISTS idx_push_events_device_received
             ON push_events(device_id, received_ts DESC);
         CREATE INDEX IF NOT EXISTS idx_push_events_devid_received
             ON push_events(dev_id_text, received_ts DESC);
         CREATE TABLE IF NOT EXISTS ops_expired_incoming (
             day INTEGER PRIMARY KEY, total INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS expired_sms_keys (
             dedupe_key TEXT PRIMARY KEY,
             event_id INTEGER NOT NULL,
             expires_ts INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS sms_inbox (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             event_id INTEGER UNIQUE,
             device_id INTEGER,
             instance_id TEXT DEFAULT '',
             dev_id_text TEXT DEFAULT '',
             slot INTEGER,
             peer TEXT DEFAULT '',
             content TEXT DEFAULT '',
             received_ts INTEGER DEFAULT 0,
             event_ts INTEGER DEFAULT 0,
             is_read INTEGER DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS idx_sms_inbox_received
             ON sms_inbox(received_ts DESC, id DESC);
         CREATE INDEX IF NOT EXISTS idx_sms_inbox_unread
             ON sms_inbox(is_read, received_ts DESC);
         CREATE INDEX IF NOT EXISTS idx_sms_inbox_device
             ON sms_inbox(device_id, received_ts DESC);
         CREATE TABLE IF NOT EXISTS sms_sent (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             request_key TEXT UNIQUE,
             device_id INTEGER,
             instance_id TEXT DEFAULT '',
             dev_id_text TEXT DEFAULT '',
             slot INTEGER,
             phone TEXT DEFAULT '',
             content TEXT DEFAULT '',
             status TEXT DEFAULT '',
             detail TEXT DEFAULT '',
             created_ts INTEGER DEFAULT 0,
             updated_ts INTEGER DEFAULT 0,
             last_event_id INTEGER
         );
         CREATE INDEX IF NOT EXISTS idx_sms_sent_device_created
             ON sms_sent(device_id, created_ts DESC);
         CREATE INDEX IF NOT EXISTS idx_sms_sent_status
             ON sms_sent(status, updated_ts DESC);
         CREATE TABLE IF NOT EXISTS call_records (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             call_key TEXT UNIQUE,
             device_id INTEGER,
             instance_id TEXT DEFAULT '',
             dev_id_text TEXT DEFAULT '',
             direction TEXT DEFAULT '',
             slot INTEGER,
             peer TEXT DEFAULT '',
             state TEXT DEFAULT '',
             started_ts INTEGER DEFAULT 0,
             started_estimated INTEGER NOT NULL DEFAULT 0,
             answered_ts INTEGER DEFAULT 0,
             ended_ts INTEGER DEFAULT 0,
             duration_secs INTEGER DEFAULT 0,
             last_event_id INTEGER,
             updated_ts INTEGER DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS idx_call_records_device_started
             ON call_records(device_id, started_ts DESC);
         CREATE INDEX IF NOT EXISTS idx_call_records_state
             ON call_records(state, updated_ts DESC);",
    )
    .map_err(|e| format!("推送四表建表失败: {e}"))?;
    // 存量半成品表缺列补齐（新表已全列，此处无副作用）
    ensure_columns(
        conn,
        "push_events",
        &[
            ("dedupe_key", "TEXT"),
            ("msg_type", "INTEGER"),
            ("sub_type", "INTEGER"),
            ("code", "INTEGER"),
            ("device_id", "INTEGER"),
            ("dev_id_text", "TEXT DEFAULT ''"),
            ("instance_id", "TEXT DEFAULT ''"),
            ("slot", "INTEGER"),
            ("peer", "TEXT DEFAULT ''"),
            ("summary", "TEXT DEFAULT ''"),
            ("raw_json", "TEXT DEFAULT ''"),
            ("parse_status", "TEXT DEFAULT 'ok'"),
            ("source_ip", "TEXT DEFAULT ''"),
            ("received_ts", "INTEGER DEFAULT 0"),
            ("event_ts", "INTEGER DEFAULT 0"),
        ],
    )?;
    ensure_columns(
        conn,
        "sms_inbox",
        &[
            ("event_id", "INTEGER"),
            ("device_id", "INTEGER"),
            ("instance_id", "TEXT DEFAULT ''"),
            ("dev_id_text", "TEXT DEFAULT ''"),
            ("slot", "INTEGER"),
            ("peer", "TEXT DEFAULT ''"),
            ("content", "TEXT DEFAULT ''"),
            ("received_ts", "INTEGER DEFAULT 0"),
            ("event_ts", "INTEGER DEFAULT 0"),
            ("is_read", "INTEGER DEFAULT 0"),
        ],
    )?;
    ensure_columns(
        conn,
        "sms_sent",
        &[
            ("request_key", "TEXT"),
            ("device_id", "INTEGER"),
            ("instance_id", "TEXT DEFAULT ''"),
            ("dev_id_text", "TEXT DEFAULT ''"),
            ("slot", "INTEGER"),
            ("phone", "TEXT DEFAULT ''"),
            ("content", "TEXT DEFAULT ''"),
            ("status", "TEXT DEFAULT ''"),
            ("detail", "TEXT DEFAULT ''"),
            ("created_ts", "INTEGER DEFAULT 0"),
            ("updated_ts", "INTEGER DEFAULT 0"),
            ("last_event_id", "INTEGER"),
        ],
    )?;
    ensure_columns(
        conn,
        "call_records",
        &[
            ("call_key", "TEXT"),
            ("device_id", "INTEGER"),
            ("instance_id", "TEXT DEFAULT ''"),
            ("dev_id_text", "TEXT DEFAULT ''"),
            ("direction", "TEXT DEFAULT ''"),
            ("slot", "INTEGER"),
            ("peer", "TEXT DEFAULT ''"),
            ("state", "TEXT DEFAULT ''"),
            ("started_ts", "INTEGER DEFAULT 0"),
            ("started_estimated", "INTEGER NOT NULL DEFAULT 0"),
            ("answered_ts", "INTEGER DEFAULT 0"),
            ("ended_ts", "INTEGER DEFAULT 0"),
            ("duration_secs", "INTEGER DEFAULT 0"),
            ("last_event_id", "INTEGER"),
            ("updated_ts", "INTEGER DEFAULT 0"),
        ],
    )?;
    Ok(())
}

/// 预览表身份列预留（复核 01 接口契约）：comm_wifi_previews /
/// config_previews 的表结构归 comm/config 路定义，本层只在存量表
/// 已存在时幂等补 `device_instances_json` 列（JSON 数组，元素
/// {id,instance_id,devId,mac,ip}，由 B 路在生成预览时写入、
/// 执行前与 get_device_identity 核对）。表尚不存在时不建表，
/// B 路建表时应带此列或调用 Db::ensure_preview_identity_columns。
fn ensure_preview_identity_columns(conn: &Connection) -> Result<(), String> {
    for table in ["comm_wifi_previews", "config_previews"] {
        ensure_columns(
            conn,
            table,
            &[("device_instances_json", "TEXT NOT NULL DEFAULT '[]'")],
        )?;
    }
    Ok(())
}

/// 设备身份快照（预览核对用，复核 01）：instance_id + 硬件标识。
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceIdentity {
    pub id: i64,
    pub instance_id: String,
    pub dev_id: String,
    pub mac: String,
    pub ip: String,
    pub port: i64,
}

const DB_WRITE_HINT: &str =
    "请检查 BMDB 路径、数据卷读写模式和目录权限（官方镜像默认 UID/GID 1000:1000），保留原数据库";

/// SQLite WAL 需要在数据库同目录创建、删除旁路文件。独占创建空白临时文件，
/// 不用现有数据库文件测试写入，也不覆盖其他进程创建的文件。
fn check_db_directory(path: &Path) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| {
        format!(
            "创建数据库目录 {} 失败: {e}。{DB_WRITE_HINT}",
            parent.display()
        )
    })?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let probe = parent.join(format!(".lvyou-write-{}-{stamp}", std::process::id()));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|e| {
            format!(
                "数据库目录 {} 无法写入: {e}。{DB_WRITE_HINT}",
                parent.display()
            )
        })?;
    std::fs::remove_file(&probe)
        .map_err(|e| format!("无法删除临时文件 {}: {e}。{DB_WRITE_HINT}", probe.display()))
}

#[cfg(unix)]
fn restrict_db_permissions(path: &Path, require_private: bool) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    for suffix in ["", "-wal", "-shm"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let file = Path::new(&name);
        let context = |e| format!("无法收紧数据库文件 {} 的权限: {e}。{DB_WRITE_HINT}", file.display());
        let meta = match std::fs::symlink_metadata(file) {
            Ok(meta) => meta,
            Err(e) if !suffix.is_empty() && e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(context(e)),
        };
        if !meta.is_file() {
            return Err(format!("数据库及其辅助文件必须是普通文件: {}。{DB_WRITE_HINT}", file.display()));
        }
        if meta.permissions().mode() & 0o7777 != 0o600 {
            let handle = std::fs::File::open(file).map_err(context)?;
            let opened = handle.metadata().map_err(context)?;
            if (opened.dev(), opened.ino()) != (meta.dev(), meta.ino()) {
                return Err(format!("数据库文件在权限检查期间发生变化: {}。{DB_WRITE_HINT}", file.display()));
            }
            let changed = handle.set_permissions(std::fs::Permissions::from_mode(0o600));
            let current = std::fs::symlink_metadata(file).map_err(context)?;
            if !current.is_file() || (current.dev(), current.ino()) != (opened.dev(), opened.ino()) {
                return Err(format!("数据库文件在权限检查期间发生变化: {}。{DB_WRITE_HINT}", file.display()));
            }
            if current.permissions().mode() & 0o7777 != 0o600 {
                let reason = changed.err().map(|e| e.to_string())
                    .unwrap_or_else(|| "挂载未应用权限变更".to_owned());
                let diagnostic = format!(
                    "无法收紧数据库文件 {} 的权限（当前 {:04o}）: {reason}。{DB_WRITE_HINT}",
                    file.display(), current.permissions().mode() & 0o7777,
                );
                if require_private {
                    return Err(diagnostic);
                }
                eprintln!("警告：{diagnostic}。保留已有数据库访问权限；请由管理员核对 NAS ACL");
            }
        }
    }
    Ok(())
}

impl Db {
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::open_checked(path, false, |_| Ok(()))
    }

    // 服务入口先在同一个连接上做升级前检查，再建表或修改 user_version。
    pub(crate) fn open_checked(
        path: &Path,
        require_existing: bool,
        before_migration: impl FnOnce(&mut Connection) -> Result<(), String>,
    ) -> Result<Self, String> {
        if require_existing
            && !path
                .try_exists()
                .map_err(|e| format!("无法检查旧库: {e}。{DB_WRITE_HINT}"))?
        {
            return Err(format!("BMREQUIREDB=1，未找到旧数据库。{DB_WRITE_HINT}"));
        }
        #[cfg(unix)]
        let require_private = match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => meta.len() == 0,
            Ok(_) => return Err(format!("数据库文件必须是普通文件，不支持符号链接: {}。{DB_WRITE_HINT}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
            Err(e) => return Err(format!("无法检查数据库文件: {e}。{DB_WRITE_HINT}")),
        };
        check_db_directory(path)?;
        if path.is_dir() {
            return Err(format!(
                "BMDB 必须是数据库文件路径，不能是目录 {}",
                path.display()
            ));
        }
        // 阶段2集成（D路安全审查 P2）：先以 0600 预建空 DB 文件，
        // 使 SQLite 随后创建的 -wal/-shm 尽量继承紧权限；打开后再
        // 对三文件统一收紧（见下方）。
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            if !require_existing && !path.exists() {
                if let Ok(f) = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(path)
                {
                    drop(f);
                }
            }
        }
        let mut flags = rusqlite::OpenFlags::default();
        if require_existing {
            flags.remove(rusqlite::OpenFlags::SQLITE_OPEN_CREATE);
        }
        let mut conn = Connection::open_with_flags(path, flags)
            .map_err(|e| format!("打开数据库 {} 失败: {e}。{DB_WRITE_HINT}", path.display()))?;
        if conn
            .is_readonly(rusqlite::DatabaseName::Main)
            .map_err(|e| e.to_string())?
        {
            return Err(format!("数据库 {} 仅可读。{DB_WRITE_HINT}", path.display()));
        }
        #[cfg(unix)]
        restrict_db_permissions(path, require_private)?;
        // 升级前检查（VACUUM INTO/事务）也需要等待其他连接释放锁；
        // 必须在 before_migration 之前设置，否则其等待时间为 0。
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| format!("设置数据库忙等待超时失败: {e}"))?;
        before_migration(&mut conn)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA busy_timeout=5000;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS sessions (
                 token_hash TEXT PRIMARY KEY,
                 username   TEXT NOT NULL DEFAULT '',
                 exp        INTEGER NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS idx_sessions_exp ON sessions(exp);
             CREATE TABLE IF NOT EXISTS settings (
                 key   TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS devices (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 devId VARCHAR(128) UNIQUE,
                 grp VARCHAR(64) DEFAULT 'auto',
                 ip VARCHAR(45) NOT NULL UNIQUE,
                 port INTEGER DEFAULT 80,
                 mac VARCHAR(32) UNIQUE,
                 user VARCHAR(64) DEFAULT '',
                 passwd VARCHAR(64) DEFAULT '',
                 status VARCHAR(32) DEFAULT 'unknown',
                 lastSeen BIGINT DEFAULT 0,
                 sim1number VARCHAR(32) DEFAULT '',
                 sim1operator VARCHAR(64) DEFAULT '',
                 sim1signal INTEGER DEFAULT 0,
                 sim1_status TEXT DEFAULT '',
                 sim1_plmn TEXT DEFAULT '',
                 sim2number VARCHAR(32) DEFAULT '',
                 sim2operator VARCHAR(64) DEFAULT '',
                 sim2signal INTEGER DEFAULT 0,
                 sim2_status TEXT DEFAULT '',
                 sim2_plmn TEXT DEFAULT '',
                 token TEXT DEFAULT '',
                 model TEXT DEFAULT '',
                 firmware_version VARCHAR(64) DEFAULT '',
                 current_wifi TEXT DEFAULT '',
                 wifi_signal INTEGER DEFAULT 0,
                 instance_id TEXT DEFAULT '',
                 last_seen_source TEXT DEFAULT '',
                 last_heartbeat_ts BIGINT DEFAULT 0,
                 identity_unconfirmed INTEGER DEFAULT 0,
                 alias VARCHAR(128) DEFAULT '',
                 created VARCHAR(32) DEFAULT ''
             );
             CREATE TABLE IF NOT EXISTS rate_events (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 scope VARCHAR(32) NOT NULL,
                 rkey VARCHAR(160) NOT NULL,
                 ts INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_rate_scope_key_ts
                 ON rate_events(scope, rkey, ts);
             CREATE TABLE IF NOT EXISTS audit_log (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 ts INTEGER NOT NULL,
                 action VARCHAR(64) NOT NULL,
                 device_id INTEGER,
                 ip VARCHAR(64) DEFAULT '',
                 detail TEXT DEFAULT ''
             );
             CREATE INDEX IF NOT EXISTS idx_audit_ts ON audit_log(ts);
             CREATE INDEX IF NOT EXISTS idx_audit_device ON audit_log(device_id, ts);",
        )
        .map_err(|e| format!("初始化数据库表失败: {e}"))?;
        // v5.1.1 逐版本迁移（user_version）：旧 schema 缺
        // signal/firmware/port/instance_id 等列均在此补齐，幂等。
        migrate_devices(&conn)?;
        // 预览表身份列预留（表结构归 comm/config 路定义；存量表
        // 已存在时在此补 device_instances_json 列，B 路接线核对）。
        ensure_preview_identity_columns(&conn)?;
        // DB 含口令哈希/设备凭据/配置快照，收紧为 0600（原版未收紧，P1）。
        // -wal/-shm 运行期含同等敏感页，一并收紧（D路审查实测曾为 0640）。
        #[cfg(unix)]
        restrict_db_permissions(path, require_private)?;
        Ok(Db(Mutex::new(conn)))
    }

    /// 获取单连接 SQLite 互斥锁；若前一次持锁线程意外 panic 导致锁毒化，
    /// 则清除毒化标记并尽力执行 `ROLLBACK` 清理可能残留的未提交事务后恢复访问，
    /// 避免整站永久 500。取舍说明：本库为单连接 SQLite，锁内不维护跨请求易损
    /// 内存状态，数据一致性由 SQLite 事务回滚保障（未处于事务中时 ROLLBACK 报错忽略即可）。
    pub fn lock_conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| {
            self.0.clear_poison();
            let conn = e.into_inner();
            let _ = conn.execute_batch("ROLLBACK");
            conn
        })
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>, String> {
        Ok(self.lock_conn())
    }

    pub fn health_check(&self) -> Result<(), String> {
        let conn = self.lock()?;
        conn.query_row("SELECT 1", [], |_| Ok(()))
            .map_err(|e| e.to_string())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, String> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT value FROM settings WHERE key=?1",
            params![key],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn insert_session(&self, token_hash: &str, username: &str, exp: i64) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT OR REPLACE INTO sessions(token_hash,username,exp) VALUES(?1,?2,?3)",
            params![token_hash, username, exp],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 返回 (username, exp)；不存在返回 None。过期判断由调用方做，
    /// 以便区分「未登录」与「已过期」文案（与原版中间件一致）。
    pub fn get_session(&self, token_hash: &str) -> Result<Option<(String, i64)>, String> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT username, exp FROM sessions WHERE token_hash=?1",
            params![token_hash],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn delete_session(&self, token_hash: &str) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute(
            "DELETE FROM sessions WHERE token_hash=?1",
            params![token_hash],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn delete_all_sessions(&self) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM sessions", [])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn cleanup_expired_sessions(&self) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM sessions WHERE exp<=?1", params![now_ts()])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 登录失败限流：窗口内计数（只计失败，与原版 RateLimiter 语义一致）。
    pub fn rate_count(&self, scope: &str, key: &str, period_secs: i64) -> Result<i64, String> {
        let conn = self.lock()?;
        let cutoff = now_ts() - period_secs;
        conn.execute(
            "DELETE FROM rate_events WHERE scope=?1 AND rkey=?2 AND ts<?3",
            params![scope, key, cutoff],
        )
        .map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT COUNT(*) FROM rate_events WHERE scope=?1 AND rkey=?2",
            params![scope, key],
            |r| r.get::<_, i64>(0),
        )
        .map_err(|e| e.to_string())
    }

    pub fn rate_add(&self, scope: &str, key: &str) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO rate_events(scope,rkey,ts) VALUES(?1,?2,?3)",
            params![scope, key, now_ts()],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn rate_reset(&self, scope: &str, key: &str) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute(
            "DELETE FROM rate_events WHERE scope=?1 AND rkey=?2",
            params![scope, key],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    // ---- 阶段1：设备基础数据层 ----

    /// 插入设备行，返回 id。每次登记生成新的 instance_id
    /// （不可复用，删除后重新登记必不同，复核 01）。
    /// 扫描落库时 user/passwd 必须是实际探测成功的凭据
    /// （F-04 约束，见 devices.rs 模块头），不得写死默认。
    pub fn insert_device(&self, dev: &NewDevice) -> Result<i64, String> {
        let conn = self.lock()?;
        let port = if dev.port == 0 { 80 } else { dev.port };
        let grp = if dev.grp.trim().is_empty() {
            "auto"
        } else {
            dev.grp.trim()
        };
        let mut last_err = String::new();
        for _ in 0..3 {
            match conn.execute(
                "INSERT INTO devices(devId,grp,ip,port,mac,user,passwd,status,lastSeen,alias,created,instance_id)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,'unknown',0,?8,datetime('now','localtime'),?9)",
                params![
                    null_if_empty(&dev.dev_id),
                    grp,
                    dev.ip.trim(),
                    port,
                    null_if_empty(&dev.mac),
                    dev.user,
                    dev.passwd,
                    dev.alias,
                    new_instance_id(),
                ],
            ) {
                Ok(_) => return Ok(conn.last_insert_rowid()),
                Err(e) if e.to_string().contains("instance_id") => {
                    last_err = e.to_string();
                    continue; // 随机碰撞（极罕见）：换新 instance_id 重试
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        Err(last_err)
    }

    /// 按 id 取身份快照（instance_id + devId/mac/ip/port），
    /// 供 B 路预览执行前核对（复核 01）。设备不存在返回 None。
    pub fn get_device_identity(&self, id: i64) -> Result<Option<DeviceIdentity>, String> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id,COALESCE(instance_id,''),COALESCE(devId,''),COALESCE(mac,''),ip,COALESCE(port,80)              FROM devices WHERE id=?1",
            params![id],
            |r| {
                Ok(DeviceIdentity {
                    id: r.get(0)?,
                    instance_id: r.get(1)?,
                    dev_id: r.get(2)?,
                    mac: r.get(3)?,
                    ip: r.get(4)?,
                    port: r.get(5)?,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    /// 预览身份核对：设备须仍存在、instance_id 非空且相等，
    /// 硬件标识凡期望非空者须相等（mac 大小写不敏感）。
    /// 返回 false 时调用方必须拒绝执行并要求重新预览（复核 01）。
    pub fn verify_device_identity(
        &self,
        id: i64,
        instance_id: &str,
        dev_id: Option<&str>,
        mac: Option<&str>,
        ip: Option<&str>,
    ) -> Result<bool, String> {
        let Some(dev) = self.get_device(id)? else {
            return Ok(false);
        };
        Ok(dev.identity_matches(instance_id, dev_id, mac, ip))
    }

    /// 幂等补预览表 device_instances_json 列（表已存在时）。
    /// B 路在 comm/config 建表后可调用；Db::open 已对存量表调用。
    pub fn ensure_preview_identity_columns(&self) -> Result<(), String> {
        let conn = self.lock()?;
        ensure_preview_identity_columns(&conn)
    }

    pub fn get_device(&self, id: i64) -> Result<Option<DeviceRecord>, String> {
        let conn = self.lock()?;
        conn.query_row(
            &format!("SELECT {DEVICE_COLS} FROM devices WHERE id=?1"),
            params![id],
            row_to_device,
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    /// 设备列表：分页 + q/group 过滤（contract.md §1.3 #7 口径）。
    /// 返回 (本页行, 过滤后总数, 过滤后 online 数, 过滤后 offline 数)；
    /// online/offline 按 lastSeen 派生窗口（devices::ONLINE_WINDOW_SECS），
    /// 修原版永不离线。纯 DB 读，不探测设备。
    pub fn list_devices(
        &self,
        page: i64,
        page_size: i64,
        q: &str,
        group: &str,
        now: i64,
    ) -> Result<(Vec<DeviceRecord>, i64, i64, i64), String> {
        self.list_devices_with_window(page, page_size, q, group, now, ONLINE_WINDOW_SECS)
    }

    pub fn list_devices_with_window(
        &self,
        page: i64,
        page_size: i64,
        q: &str,
        group: &str,
        now: i64,
        window_secs: i64,
    ) -> Result<(Vec<DeviceRecord>, i64, i64, i64), String> {
        let conn = self.lock()?;
        let mut where_sql = String::from(" WHERE 1=1");
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        let group = group.trim();
        if !group.is_empty() && group != "all" {
            where_sql.push_str(" AND grp=?");
            args.push(Box::new(group.to_string()));
        }
        let q = q.trim();
        if !q.is_empty() {
            let pattern = format!("%{}%", escape_like(q));
            where_sql.push_str(
                " AND (LOWER(ip) LIKE LOWER(?) ESCAPE '\\' \
                 OR LOWER(COALESCE(mac,'')) LIKE LOWER(?) ESCAPE '\\' \
                 OR LOWER(COALESCE(devId,'')) LIKE LOWER(?) ESCAPE '\\' \
                 OR LOWER(COALESCE(alias,'')) LIKE LOWER(?) ESCAPE '\\' \
                 OR LOWER(COALESCE(sim1number,'')) LIKE LOWER(?) ESCAPE '\\' \
                 OR LOWER(COALESCE(sim2number,'')) LIKE LOWER(?) ESCAPE '\\' \
                 OR LOWER(COALESCE(sim1operator,'')) LIKE LOWER(?) ESCAPE '\\' \
                 OR LOWER(COALESCE(sim2operator,'')) LIKE LOWER(?) ESCAPE '\\')",
            );
            for _ in 0..8 {
                args.push(Box::new(pattern.clone()));
            }
        }
        let arg_refs: Vec<&dyn rusqlite::ToSql> = args
            .iter()
            .map(|a| a.as_ref() as &dyn rusqlite::ToSql)
            .collect();
        let cutoff = now
            - if window_secs > 0 {
                window_secs
            } else {
                ONLINE_WINDOW_SECS
            };
        let (total, online): (i64, i64) = conn
            .query_row(
                &format!(
                    "SELECT COUNT(*), COALESCE(SUM(CASE WHEN substr(ip,1,8)<>'__stale_' AND COALESCE(last_seen_source,'')<>'identity_conflict' AND lastSeen>0 AND lastSeen>=? THEN 1 ELSE 0 END),0) \
                     FROM devices{where_sql}"
                ),
                rusqlite::params_from_iter(
                    std::iter::once(&cutoff as &dyn rusqlite::ToSql)
                        .chain(arg_refs.iter().copied()),
                ),
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .map_err(|e| e.to_string())?;
        let offset = (page.max(1) - 1).saturating_mul(page_size.max(1));
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {DEVICE_COLS} FROM devices{where_sql} \
                 ORDER BY created DESC, id DESC LIMIT ? OFFSET ?"
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(arg_refs.iter().copied().chain([
                    &page_size as &dyn rusqlite::ToSql,
                    &offset as &dyn rusqlite::ToSql,
                ])),
                row_to_device,
            )
            .map_err(|e| e.to_string())?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(|e| e.to_string())?);
        }
        Ok((items, total, online, total - online))
    }

    /// One read statement gives the probe a consistent device-list snapshot.
    /// Keep valid rows if decoding fails, and do not hold the lock while probing.
    pub(crate) fn probe_devices(&self) -> (Vec<DeviceRecord>, Result<(), String>) {
        const LIMIT: usize = 200_000;
        let mut devices = Vec::new();
        let read = (|| {
            let conn = self.lock()?;
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {DEVICE_COLS} FROM devices ORDER BY created DESC, id DESC LIMIT ?1"
                ))
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([(LIMIT + 1) as i64], row_to_device)
                .map_err(|e| e.to_string())?;
            for row in rows {
                if devices.len() == LIMIT {
                    return Err("设备数超出单轮探活上限".to_owned());
                }
                devices.push(row.map_err(|e| e.to_string())?);
            }
            Ok(())
        })();
        (devices, read)
    }

    /// 成功接触设备后刷新 lastSeen（ping/stat/readcard 成功时调用）。
    /// 同时把存量 status 置 online 兼容旧口径；API 展示仍走派生。
    /// v1.2 A路：旧签名保留兼容既有调用方（device_routes 探活/
    /// stat/ping），等价于 touch_with_source(.., "probe")——
    /// 主动探活成功即标 source=probe。
    pub fn touch_last_seen(&self, id: i64, ts: i64) -> Result<(), String> {
        self.touch_with_source(id, ts, "probe")
    }

    /// Bind an asynchronous reply to the exact registration and endpoint.
    pub fn touch_instance(
        &self,
        dev: &DeviceRecord,
        ts: i64,
        source: &str,
    ) -> Result<bool, String> {
        self.touch_bound(
            dev.id,
            ts,
            source,
            Some((&dev.instance_id, &dev.ip, dev.port)),
        )
    }

    /// Quarantine a saved endpoint only while the same registration remains.
    /// Preserve SIM numbers and other historical data, but do not mark online
    /// until the row is explicitly rescanned.
    pub(crate) fn mark_identity_conflict(&self, dev: &DeviceRecord) -> Result<bool, String> {
        let conn = self.lock()?;
        let n = conn.execute(
            "UPDATE devices SET status='offline',last_seen_source='identity_conflict',token=''
             WHERE id=?1 AND instance_id=?2 AND ip=?3 AND COALESCE(port,80)=?4 AND COALESCE(devId,'')=?5",
            params![dev.id,dev.instance_id,dev.ip,dev.port,dev.dev_id],
        ).map_err(|e|e.to_string())?;
        Ok(n==1)
    }

    pub fn touch_push(
        &self,
        id: i64,
        instance: &str,
        ts: i64,
        source: &str,
    ) -> Result<bool, String> {
        self.touch_bound(id, ts, source, Some((instance, "", 0)))
    }

    /// 带来源的 lastSeen 刷新。source 取值：heartbeat（998/100
    /// 推送心跳）/ probe（ping/stat/readcard 主动探活）/ scan
    /// （扫描发现，扫描路接线时用）；未知来源原样存（柔性），
    /// 空串不覆盖已有来源。heartbeat 时同步 last_heartbeat_ts。
    /// 只前进不后退：ts 小于现 lastSeen 时不回拨（时钟偏差/乱序
    /// 推送防把在线设备打回离线），但来源/心跳仍按本次更新。
    pub fn touch_with_source(&self, id: i64, ts: i64, source: &str) -> Result<(), String> {
        self.touch_bound(id, ts, source, None).map(|_| ())
    }

    fn touch_bound(
        &self,
        id: i64,
        ts: i64,
        source: &str,
        bound: Option<(&str, &str, i64)>,
    ) -> Result<bool, String> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE devices SET \
             lastSeen=MAX(COALESCE(lastSeen,0), ?2), status='online', \
             last_seen_source=CASE WHEN ?3='' OR ?2<COALESCE(lastSeen,0) THEN COALESCE(last_seen_source,'') ELSE ?3 END, \
             last_heartbeat_ts=CASE WHEN ?3='heartbeat' \
                 THEN MAX(COALESCE(last_heartbeat_ts,0), ?2) \
                 ELSE COALESCE(last_heartbeat_ts,0) END \
             WHERE id=?1 AND (?4 IS NULL OR (instance_id=?4 AND (?5='' OR (ip=?5 AND COALESCE(port,80)=?6)))) AND COALESCE(last_seen_source,'')<>'identity_conflict'",
            params![id, ts, source, bound.map(|b|b.0), bound.map(|b|b.1), bound.map(|b|b.2)],
        )
        .map_err(|e| e.to_string())?;
        Ok(updated == 1)
    }

    // ---- v1.2 A路：推送事件存储 ----

    /// 推送设备识别：devId 精确匹配优先（非空时），其次来源 IP
    /// 匹配 devices.ip。返回 (device_id, instance_id)；都未命中
    /// 返回 None（调用方仍落库 device_id=NULL，不丢事件）。
    /// devId 命中但与来源 IP 不一致时仍认 devId（设备 DHCP 换
    /// IP 常见；鉴权已过 secret+私网双门，见 push.rs）。
    /// 已上报未知硬件 ID 时，仅在登记未保存真实 ID 时才能按 IP 回退。
    pub fn find_device_for_push(
        &self,
        dev_id_text: &str,
        source_ip: &str,
    ) -> Result<Option<(i64, String)>, String> {
        let conn = self.lock()?;
        let dev = dev_id_text.trim();
        if !dev.is_empty() {
            let hit = conn
                .query_row(
                    "SELECT id, COALESCE(instance_id,'') FROM devices WHERE devId=?1",
                    params![dev],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if hit.is_some() {
                return Ok(hit);
            }
        }
        let ip = source_ip.trim();
        if !ip.is_empty() {
            return conn
                .query_row(
                    "SELECT id, COALESCE(instance_id,'') FROM devices WHERE ip=?1
                     AND (?2='' OR TRIM(COALESCE(devId,''))='' OR devId=ip)",
                    params![ip, dev],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string());
        }
        Ok(None)
    }

    /// 501 在同一事务内写入事件与收件箱。旧版本只写了事件的记录
    /// 可经原样重投补入，保留最初收到的时间、设备和卡槽，不更改已读状态。
    pub fn store_push(
        &self,
        ev: &PushEventInsert,
        content: &str,
        retention_days: i64,
    ) -> Result<(i64, bool), String> {
        self.store_push_projected(ev, content, retention_days, &[], |_, _| Ok(()))
    }

    pub(crate) fn store_push_projected(
        &self,
        ev: &PushEventInsert,
        content: &str,
        retention_days: i64,
        legacy_keys: &[String],
        project: impl FnOnce(&Connection, i64) -> Result<(), String>,
    ) -> Result<(i64, bool), String> {
        let mut conn = self.lock()?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let (scoped, tombstone_keys) = Self::push_key(&tx, ev, legacy_keys).map_err(|e| e.to_string())?;
        if ev.msg_type != Some(501) {
            let (id, duplicate) = Self::insert_push_event(&tx, ev, scoped.as_deref())?;
            if !duplicate {
                project(&tx, id)?;
            }
            tx.commit().map_err(|e| e.to_string())?;
            return Ok((id, duplicate));
        }
        for key in tombstone_keys {
            let expired: Option<(i64,i64)> = tx.query_row(
                "SELECT event_id,expires_ts FROM expired_sms_keys WHERE dedupe_key=?1 AND expires_ts>?2",
                params![key, ev.received_ts], |r| Ok((r.get(0)?,r.get(1)?)),
            ).optional().map_err(|e| e.to_string())?;
            if let Some((id,expires)) = expired {
                // Safely promote an identified prior key to the stable scope
                // without extending its retention. A later DHCP move can
                // then deduplicate even after the historical event is purged.
                if let Some(primary)=&scoped {
                    tx.execute(
                        "INSERT INTO expired_sms_keys(dedupe_key,event_id,expires_ts) VALUES(?1,?2,?3)
                         ON CONFLICT(dedupe_key) DO UPDATE SET event_id=excluded.event_id,expires_ts=excluded.expires_ts
                         WHERE expired_sms_keys.expires_ts<=?4",
                        params![primary,id,expires,ev.received_ts],
                    ).map_err(|e|e.to_string())?;
                }
                tx.commit().map_err(|e|e.to_string())?;
                return Ok((id, true));
            }
        }
        let (id, duplicate) = Self::insert_push_event(&tx, ev, scoped.as_deref())?;
        let cutoff = if retention_days > 0 {
            ev.received_ts
                .saturating_sub(retention_days.saturating_mul(86_400))
        } else {
            0
        };
        let needs_inbox: bool = tx
            .query_row(
                "SELECT NOT EXISTS (SELECT 1 FROM sms_inbox WHERE event_id=?1)
                    AND (received_ts>=?2 OR COALESCE(received_ts,0)=0)
                 FROM push_events WHERE id=?1 AND msg_type=501",
                params![id, cutoff],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if needs_inbox {
            let n = tx
                .execute(
                    "INSERT INTO sms_inbox(event_id,device_id,dev_id_text,instance_id,slot,peer,content,
                         received_ts,event_ts,is_read)
                     SELECT id,device_id,dev_id_text,instance_id,slot,peer,?2,received_ts,event_ts,0
                     FROM push_events WHERE id=?1",
                    params![id, content],
                )
                .map_err(|e| e.to_string())?;
            if n != 1 {
                return Err("501 收件箱未写入".to_string());
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok((id, duplicate))
    }

    // Previously source-prefixed hashes for registered devices lacking devId
    // depend on their old IP. The instance is stable; consult actual recorded
    // source IPs only for this same registered instance (bounded DHCP history).
    pub(crate) fn push_sources_for_instance(&self, id: i64, instance: &str) -> Result<Vec<String>, String> {
        if instance.is_empty() { return Ok(Vec::new()); }
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT source_ip FROM push_events WHERE device_id=?1 AND instance_id=?2 AND source_ip<>'' GROUP BY source_ip ORDER BY MAX(id) DESC LIMIT 128"
        ).map_err(|e| e.to_string())?;
        let rows = stmt.query_map(params![id, instance], |r| r.get(0)).map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<Vec<String>>>().map_err(|e| e.to_string())
    }

    // Match legacy rows only when the stored registration instance or the
    // exact unknown source+devId matches. Old unbound device-only tombstones
    // cannot establish source identity and deliberately do not suppress SMS.
    fn push_key(conn: &Connection, ev: &PushEventInsert, legacy_keys: &[String]) -> rusqlite::Result<(Option<String>, Vec<String>)> {
        use sha2::{Digest, Sha256};
        let base = ev.dedupe_key.trim();
        if base.is_empty() { return Ok((None, Vec::new())); }
        let scope = if !ev.instance_id.is_empty() {
            format!("instance:{}", ev.instance_id)
        } else {
            format!("unbound:{}:{}:{}", ev.source_ip, ev.dev_id_text.len(), ev.dev_id_text)
        };
        // Match the historical suffixes as well as the unscoped pre-5.8 rows.
        let old_scope = if !ev.instance_id.is_empty() {
            scope.clone()
        } else if !ev.dev_id_text.is_empty() {
            format!("device:{}", ev.dev_id_text)
        } else {
            format!("source:{}", ev.source_ip)
        };
        let scoped_key = |base: &str, scope: &str| format!("{base}|{:x}", Sha256::digest(scope.as_bytes()));
        let primary = scoped_key(base, &scope);
        let mut tombstones = Vec::new();
        let mut existing = None;
        for candidate in std::iter::once(base).chain(legacy_keys.iter().map(String::as_str)) {
            let current = scoped_key(candidate, &scope);
            let old = scoped_key(candidate, &old_scope);
            // The instance suffix is trustworthy regardless of base format.
            // For unresolved events only the new scope, or the ca99705 source-
            // prefixed primary hash, provides enough identity to use tombstones.
            tombstones.push(current.clone());
            if !ev.instance_id.is_empty() || candidate == base {
                if !tombstones.contains(&old) { tombstones.push(old.clone()); }
            }
            if ev.instance_id.is_empty() && candidate == base && !legacy_keys.is_empty() {
                tombstones.push(candidate.to_string());
            }
            for key in [current, old, candidate.to_owned()] {
                let matches: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM push_events WHERE dedupe_key=?1 AND
                     ((?2<>'' AND COALESCE(instance_id,'')=?2) OR
                      (?2='' AND COALESCE(instance_id,'')='' AND COALESCE(dev_id_text,'')=?3 AND COALESCE(source_ip,'')=?4)))",
                    params![key, ev.instance_id, ev.dev_id_text, ev.source_ip],
                    |r| r.get(0),
                )?;
                if matches && existing.is_none() { existing = Some(key); }
            }
        }
        if let Some(matched)=existing {
            if matched != primary {
                // Keep the event and its projections unchanged; rename only
                // the key proved to represent this exact source/instance.
                // This makes later retention tombstones independent of IP.
                let occupied: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM push_events WHERE dedupe_key=?1)",
                    [&primary], |r|r.get(0),
                )?;
                if !occupied {
                    conn.execute("UPDATE push_events SET dedupe_key=?1 WHERE dedupe_key=?2", params![primary,matched])?;
                    return Ok((Some(primary), tombstones));
                }
            }
            return Ok((Some(matched), tombstones));
        }
        Ok((Some(primary), tombstones))
    }

    fn insert_push_event(
        conn: &Connection,
        ev: &PushEventInsert,
        dedupe: Option<&str>,
    ) -> Result<(i64, bool), String> {
        let n = conn
            .execute(
                "INSERT OR IGNORE INTO push_events(\
                 dedupe_key,msg_type,sub_type,code,device_id,dev_id_text,\
                 instance_id,slot,peer,summary,raw_json,parse_status,\
                 source_ip,received_ts,event_ts) \
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
                params![
                    dedupe,
                    ev.msg_type,
                    ev.sub_type,
                    ev.code,
                    ev.device_id,
                    ev.dev_id_text,
                    ev.instance_id,
                    ev.slot,
                    ev.peer,
                    ev.summary,
                    ev.raw_json,
                    ev.parse_status,
                    ev.source_ip,
                    ev.received_ts,
                    ev.event_ts,
                ],
            )
            .map_err(|e| e.to_string())?;
        if n > 0 {
            return Ok((conn.last_insert_rowid(), false));
        }
        // INSERT OR IGNORE 未插入 = dedupe_key 冲突（或极端约束），
        // 回查既有行 id 判重；查不到则报内部错误不假成功。
        let existing: Option<i64> = match dedupe {
            Some(k) => conn
                .query_row(
                    "SELECT id FROM push_events WHERE dedupe_key=?1",
                    params![k],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .map_err(|e| e.to_string())?,
            None => None,
        };
        match existing {
            Some(id) => Ok((id, true)),
            None => Err("push_events 插入被忽略且无既有行".to_string()),
        }
    }

    /// 推送状态计数：(push_events 总数, sms_inbox 未读数,
    /// 最近 received_ts)。表由 schema v3 保证存在。
    pub fn push_status_counts(&self) -> Result<(i64, i64, i64), String> {
        let conn = self.lock()?;
        let event_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM push_events", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let inbox_unread: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sms_inbox WHERE COALESCE(is_read,0)=0",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        // last_received 含心跳活动（998/100 不写事件表，取两者最大）
        let last_received_ts: i64 = conn
            .query_row(
                "SELECT MAX(\
                   COALESCE((SELECT MAX(received_ts) FROM push_events),0),\
                   COALESCE((SELECT MAX(last_heartbeat_ts) FROM devices),0))",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        Ok((event_count, inbox_unread, last_received_ts))
    }

    /// 清理已读短信前仅保留近七个 UTC+8 自然日的计数，不保留号码或正文。
    /// 启动、定时、收件箱惰性清理共用此路径，累计与删除必须在同一事务。
    pub(crate) fn expire_read(
        conn: &rusqlite::Transaction<'_>,
        cutoff: i64,
        now: i64,
    ) -> rusqlite::Result<usize> {
        let start = crate::operations::week_start(now);
        conn.execute("DELETE FROM ops_expired_incoming WHERE day<?1", [start])?;
        if cutoff > start {
            conn.execute(
                "INSERT INTO ops_expired_incoming(day,total)
                 SELECT ((received_ts+28800)/86400)*86400-28800,COUNT(*) FROM sms_inbox
                 WHERE is_read=1 AND received_ts>0 AND received_ts>=?1 AND received_ts<?2
                 GROUP BY 1 ON CONFLICT(day) DO UPDATE SET total=total+excluded.total",
                params![start, cutoff],
            )?;
        }
        conn.execute(
            "DELETE FROM sms_inbox WHERE is_read=1 AND received_ts>0 AND received_ts<?1",
            [cutoff],
        )
    }

    /// 启动及定时清理：
    /// 删除 cutoff 前已读 sms_inbox 与 push_events（未读短信永不
    /// 自动删，其关联事件一并保留），返回删除总行数。
    /// sms_sent/call_records 是台账不自动删。retention_days<=0
    /// 直接返回 0（不清理语义）。
    pub fn cleanup_push_events(&self, retention_days: i64, now: i64) -> Result<i64, String> {
        if retention_days <= 0 {
            return Ok(0);
        }
        let cutoff = now - retention_days.saturating_mul(86_400);
        let mut db = self.lock()?;
        let conn = db.transaction().map_err(|e| e.to_string())?;
        // 启动清理后继续拦截一周内的相同重投，仅保存去重摘要及内部编号。
        conn.execute("DELETE FROM expired_sms_keys WHERE expires_ts<=?1", [now])
            .map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT OR REPLACE INTO expired_sms_keys(dedupe_key,event_id,expires_ts)
             SELECT dedupe_key,id,?2 FROM push_events WHERE msg_type=501
             AND dedupe_key IS NOT NULL AND received_ts>0 AND received_ts<?1
             AND id NOT IN (SELECT event_id FROM sms_inbox WHERE is_read=0 AND event_id IS NOT NULL)",
            params![cutoff, now.saturating_add(7 * 86_400)],
        )
        .map_err(|e| e.to_string())?;
        let a = Self::expire_read(&conn, cutoff, now).map_err(|e| e.to_string())?;
        // sms_push_links 由收件箱模块按需建表，未关联回执仍供人工核对。
        if conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='sms_push_links')", [], |r| r.get::<_, bool>(0)).map_err(|e| e.to_string())? {
            conn.execute("DELETE FROM sms_push_links WHERE sent_id IS NOT NULL AND updated_ts<?1",[cutoff])
                .map_err(|e| e.to_string())?;
        }
        let b = conn
            .execute(
                "DELETE FROM push_events WHERE received_ts>0 AND received_ts<?1 \
                 AND id NOT IN (SELECT event_id FROM sms_inbox WHERE is_read=0 AND event_id IS NOT NULL)",
                params![cutoff],
            )
            .map_err(|e| e.to_string())?;
        conn.commit().map_err(|e| e.to_string())?;
        Ok((a + b) as i64)
    }

    /// stat 回写：只更新 Some 且非空字段，缺失不清空旧值。
    /// 例外（显式状态优先于历史值）：
    /// - current_wifi/wifi_signal 为 Some(空/0) 表示当前未连接，清空；
    /// - 卡槽状态 NOSIM/POWOFF 且本次无信号字段时信号置 0
    ///   （历史号码/运营商/PLMN 保留，靠状态标记不可用）；
    /// - 本次 PLMN 有值但无运营商映射时运营商清空，避免旧运营商
    ///   与新 PLMN 不一致（operator 可空、plmn 有值）；
    /// - firmware 为 hwVer 拼接值且 model 缺失时现场拆分落库。
    pub fn update_device_stat(&self, id: i64, upd: &StatUpdate) -> Result<(), String> {
        let Some(cur) = self.get_device(id)? else {
            return Ok(());
        };
        self.update_instance_stat(&cur, upd).map(|_| ())
    }

    pub fn update_instance_stat(
        &self,
        dev: &DeviceRecord,
        upd: &StatUpdate,
    ) -> Result<bool, String> {
        let id = dev.id;
        let conn = self.lock()?;
        let Some(cur) = conn
            .query_row(
                &format!("SELECT {DEVICE_COLS} FROM devices WHERE id=?1"),
                [id],
                row_to_device,
            )
            .optional()
            .map_err(|e| e.to_string())?
        else {
            return Ok(false);
        };
        let pick = |new: &Option<String>, old: &str| -> String {
            match new {
                Some(v) if !v.trim().is_empty() => v.trim().to_string(),
                _ => old.to_string(),
            }
        };
        let operator = |new_op: &Option<String>,
                        new_plmn: &Option<String>,
                        old_op: &str|
         -> String {
            match new_op {
                Some(v) if !v.trim().is_empty() => v.trim().to_string(),
                _ if new_plmn.as_deref().map(str::trim).unwrap_or("").len() >= 5 => String::new(),
                _ => old_op.to_string(),
            }
        };
        let signal = |new_sig: Option<i64>, new_status: &Option<String>, old: i64| -> i64 {
            match new_sig {
                Some(v) => v,
                None if matches!(new_status.as_deref(), Some("NOSIM") | Some("POWOFF")) => 0,
                None => old,
            }
        };
        let (split_model, split_fw) = match (&upd.model, &upd.firmware_version) {
            (None, Some(fw)) => split_hw_ver(fw),
            _ => (None, None),
        };
        let model_new = upd.model.clone().or(split_model);
        let fw_new = split_fw.or_else(|| upd.firmware_version.clone());
        let updated = conn.execute(
            "UPDATE devices SET sim1number=?2, sim1operator=?3, sim1signal=?4,              sim1_status=?5, sim1_plmn=?6,              sim2number=?7, sim2operator=?8, sim2signal=?9,              sim2_status=?10, sim2_plmn=?11,              model=?12, firmware_version=?13, current_wifi=?14, wifi_signal=?15              WHERE id=?1 AND instance_id=?16 AND ip=?17 AND COALESCE(port,80)=?18 AND COALESCE(last_seen_source,'')<>'identity_conflict'",
            params![
                id,
                pick(&upd.sim1number, &cur.sim1number),
                operator(&upd.sim1operator, &upd.sim1_plmn, &cur.sim1operator),
                signal(upd.sim1signal, &upd.sim1_status, cur.sim1signal),
                pick(&upd.sim1_status, &cur.sim1_status),
                pick(&upd.sim1_plmn, &cur.sim1_plmn),
                pick(&upd.sim2number, &cur.sim2number),
                operator(&upd.sim2operator, &upd.sim2_plmn, &cur.sim2operator),
                signal(upd.sim2signal, &upd.sim2_status, cur.sim2signal),
                pick(&upd.sim2_status, &cur.sim2_status),
                pick(&upd.sim2_plmn, &cur.sim2_plmn),
                pick(&model_new, &cur.model),
                pick(&fw_new, &cur.firmware_version),
                match &upd.current_wifi {
                    Some(v) => v.clone(),
                    None => cur.current_wifi.clone(),
                },
                upd.wifi_signal.unwrap_or(cur.wifi_signal),
                dev.instance_id,dev.ip,dev.port,
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(updated == 1)
    }

    /// 更新缓存的设备 token（ctrl 层抓取/刷新后回写用；token 明文列，
    /// 兼容原版，永不进 API/审计）。
    pub fn update_device_token(&self, id: i64, token: &str) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE devices SET token=?2 WHERE id=?1",
            params![id, token],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 写审计。detail 调用方必须已脱敏（不记密码/token/短信内容）；
    /// 此处再截断到 512 字符兜底，防异常长文本灌库。
    pub fn insert_audit(
        &self,
        action: &str,
        device_id: Option<i64>,
        ip: &str,
        detail: &str,
    ) -> Result<(), String> {
        let conn = self.lock()?;
        let detail: String = detail.chars().take(512).collect();
        conn.execute(
            "INSERT INTO audit_log(ts,action,device_id,ip,detail) VALUES(?1,?2,?3,?4,?5)",
            params![now_ts(), action, device_id, ip, detail],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 最近审计（新->旧），供测试与后续审计查询路由。
    pub fn list_audit(&self, limit: i64) -> Result<Vec<AuditEntry>, String> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT id,ts,action,device_id,ip,detail FROM audit_log \
                 ORDER BY id DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit.max(1)], |r| {
                Ok(AuditEntry {
                    id: r.get(0)?,
                    ts: r.get(1)?,
                    action: r.get(2)?,
                    device_id: r.get(3)?,
                    ip: r.get(4)?,
                    detail: r.get(5)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }
}

/// push_events 插入参数（v1.2 A路，push.rs 组装）。
#[derive(Clone, Debug, Default)]
pub struct PushEventInsert {
    pub dedupe_key: String,
    pub msg_type: Option<i64>,
    pub sub_type: Option<i64>,
    pub code: Option<i64>,
    pub device_id: Option<i64>,
    pub dev_id_text: String,
    pub instance_id: String,
    pub slot: Option<i64>,
    pub peer: String,
    pub summary: String,
    pub raw_json: String,
    pub parse_status: String,
    pub source_ip: String,
    pub received_ts: i64,
    pub event_ts: i64,
}

#[derive(Clone, Debug)]
pub struct AuditEntry {
    pub id: i64,
    pub ts: i64,
    pub action: String,
    pub device_id: Option<i64>,
    pub ip: String,
    pub detail: String,
}

const DEVICE_COLS: &str = "id,COALESCE(instance_id,''),COALESCE(devId,''),COALESCE(grp,'auto'),ip,CAST(COALESCE(port,80) AS INTEGER),\
    COALESCE(mac,''),COALESCE(user,''),COALESCE(passwd,''),COALESCE(status,'unknown'),\
    CAST(COALESCE(lastSeen,0) AS INTEGER),COALESCE(sim1number,''),COALESCE(sim1operator,''),\
    CAST(COALESCE(sim1signal,0) AS INTEGER),COALESCE(sim1_status,''),COALESCE(sim1_plmn,''),\
    COALESCE(sim2number,''),COALESCE(sim2operator,''),\
    CAST(COALESCE(sim2signal,0) AS INTEGER),COALESCE(sim2_status,''),COALESCE(sim2_plmn,''),\
    COALESCE(token,''),COALESCE(model,''),COALESCE(firmware_version,''),\
    COALESCE(current_wifi,''),CAST(COALESCE(wifi_signal,0) AS INTEGER),\
    COALESCE(alias,''),COALESCE(created,''),\
    COALESCE(last_seen_source,''),CAST(COALESCE(last_heartbeat_ts,0) AS INTEGER),\
    CAST(COALESCE(identity_unconfirmed,0) AS INTEGER)";

fn row_to_device(r: &rusqlite::Row<'_>) -> rusqlite::Result<DeviceRecord> {
    Ok(DeviceRecord {
        id: r.get(0)?,
        instance_id: r.get(1)?,
        dev_id: r.get(2)?,
        grp: r.get(3)?,
        ip: r.get(4)?,
        port: r.get(5)?,
        mac: r.get(6)?,
        user: r.get(7)?,
        passwd: r.get(8)?,
        status_stored: r.get(9)?,
        last_seen: r.get(10)?,
        sim1number: r.get(11)?,
        sim1operator: r.get(12)?,
        sim1signal: r.get(13)?,
        sim1_status: r.get(14)?,
        sim1_plmn: r.get(15)?,
        sim2number: r.get(16)?,
        sim2operator: r.get(17)?,
        sim2signal: r.get(18)?,
        sim2_status: r.get(19)?,
        sim2_plmn: r.get(20)?,
        token: r.get(21)?,
        model: r.get(22)?,
        firmware_version: r.get(23)?,
        current_wifi: r.get(24)?,
        wifi_signal: r.get(25)?,
        alias: r.get(26)?,
        created: r.get(27)?,
        last_seen_source: r.get(28)?,
        last_heartbeat_ts: r.get(29)?,
        identity_unconfirmed: r.get::<_, i64>(30)? != 0,
    })
}

fn null_if_empty(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

/// LIKE 转义（contract.md §1.3：%/_/\ 已转义，配合 ESCAPE '\'）。
fn escape_like(q: &str) -> String {
    let mut out = String::with_capacity(q.len());
    for c in q.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_db_path(tag: &str) -> std::path::PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("lvyou-db-test-{}-{tag}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("data.db")
    }

    #[test]
    fn directory_check_preserves_existing_data() {
        let path = temp_db_path("directory");
        let parent = path.parent().unwrap();
        std::fs::write(&path, b"original").unwrap();
        check_db_directory(&path).unwrap();
        assert_eq!(std::fs::read_dir(parent).unwrap().count(), 1);
        assert!(Db::open(parent).err().unwrap().contains("BMDB"));
        let err = Db::open(&path.join("nested.db")).err().unwrap();
        assert!(err.contains("1000:1000"));
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn port_migration_on_legacy_schema_idempotent() {
        // 存量原版 schema（无 port、无 audit_log）打开后自动补齐，可重复打开
        let path = temp_db_path("legacy");
        {
            let conn = Connection::open(&path).unwrap();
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
                 INSERT INTO devices(ip,user,passwd) VALUES('192.168.1.10','admin','x');",
            )
            .unwrap();
        }
        for _ in 0..2 {
            let db = Db::open(&path).unwrap();
            let (items, total, online, offline) =
                db.list_devices(1, 500, "", "", now_ts()).unwrap();
            assert_eq!((total, online, offline), (1, 0, 1));
            assert_eq!(items[0].port, 80);
            db.insert_audit("restart", Some(items[0].id), "127.0.0.1", "ok")
                .unwrap();
            assert_eq!(db.list_audit(10).unwrap()[0].action, "restart");
        }
    }

    #[test]
    fn list_filter_pagination_and_online_counts() {
        let path = temp_db_path("list");
        let db = Db::open(&path).unwrap();
        let now = now_ts();
        for (ip, grp, alias) in [
            ("192.168.1.10", "auto", "alpha"),
            ("192.168.1.11", "shop", "beta"),
            ("192.168.1.12", "shop", "gamma"),
        ] {
            db.insert_device(&NewDevice {
                ip: ip.into(),
                grp: grp.into(),
                alias: alias.into(),
                user: "admin".into(),
                passwd: "mock-pass".into(),
                ..Default::default()
            })
            .unwrap();
        }
        let (items, total, online, offline) = db.list_devices(1, 2, "", "", now).unwrap();
        assert_eq!((items.len(), total, online, offline), (2, 3, 0, 3));
        let id = items[0].id;
        db.touch_last_seen(id, now).unwrap();
        let (_, total, online, offline) = db.list_devices(1, 500, "", "shop", now).unwrap();
        assert_eq!(total, 2);
        assert_eq!(online + offline, 2);
        let (items, total, _, _) = db.list_devices(1, 500, "ALPHA", "", now).unwrap();
        assert_eq!((items.len(), total), (1, 1));
        // stat 回写不清空
        db.update_device_stat(
            id,
            &StatUpdate {
                sim1number: Some("13800000000".into()),
                ..Default::default()
            },
        )
        .unwrap();
        db.update_device_stat(id, &StatUpdate::default()).unwrap();
        assert_eq!(
            db.get_device(id).unwrap().unwrap().sim1number,
            "13800000000"
        );
    }
}
