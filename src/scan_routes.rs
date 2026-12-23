//! 阶段2 A路：扫描与设备管理（groups/numbers/alias/group/delete）。
//!
//! 原版对照：backend/routes/scan.py（POST /api/scan/start、
//! GET /api/scan/status/{scan_id}）、backend/routes/devices.py
//! （groups/numbers/alias/group/delete/batch-delete）、
//! frontend/src/api/endpoints.js（字段形态）。
//!
//! 与原版刻意偏离（均为已确认修复/任务定版，逐项）：
//! - 新增 POST /api/scan/cancel/{scan_id}（原版无取消）。
//! - 扫描只接受 RFC1918 私网 IPv4 CIDR（回环仅 BMDEVALLOWLOOPBACK
//!   开发模式），拒绝公网/域名/IPv6 CIDR（修 F-16 无节制扫描；
//!   IPv6 设备本身 base_url 已加方括号可访问，扫描 v6 明确拒绝）。
//! - 主机数上限 1024（原版截断前 1024 静默少扫，此处超限 400 明示）、
//!   并发上限 32、同一时刻只允许 1 个扫描任务（第二个 409）、
//!   启动限流（platform::rate_check_and_add，fail-closed）。
//! - 进度计数真实：total/probed/found/failed 分开，恒有
//!   probed = found + failed（只计已完成探测的主机）；`scanned`
//!   兼容字段 = probed（真实已探测数，修原版 scanned=80开放数冒充）、
//!   `total_ips` 兼容字段 = total。status 只用
//!   running/done/cancelled/error（原版 pending/scanning/saving 收敛）。
//! - 落库保存实际探测成功凭据（修 F-04 写死 admin）；重扫不用
//!   默认凭据覆盖已存非默认凭据；stat 失败不清空已有 SIM（修原版
//!   upsert 整体覆盖）；凭据/IP/端口变更清缓存 token。
//! - numbers 搜索补 ip/alias/devId（修 F-20 与前端占位符不符），
//!   SQL 真分页；批量删除上限 64 + 逐台 results + 缺失显式失败
//!   （修 F-11 静默消失）；alias/group/delete 补审计（原版无）。
//!
//! v5.2.1 A路：扫描 ip 匹配无 devId/MAC 佐证 fail-closed（轮换
//! instance、identity_unconfirmed=1、不继承旧身份字段，P0-2）；
//! 扫描落库/删除与配置写入共用 per-device 锁（P1-2）；批量删除
//! 强制 confirm:true、顶层 ok 与 results 一致（P1-1/P1-8）。
//!
//! SSRF 关系：扫描是唯一允许主动探测私网的功能面，但目标仍须先过
//! 私网 CIDR 校验，只探请求指定的单个端口（默认 80），且受主机数/
//! 并发/总时长/任务数/启动限流五重边界约束；回环仅 dev 模式放行。
//! 验证阶段经 ctrl 层（validate_base 私网白名单 + Digest fetch_token
//! + stat），不绕过 ctrl 的 SSRF 校验。扫描凭据只在 worker 内存中，
//! 不进审计/日志/响应/扫描任务表。
//!
//! 扫描任务状态存自有表 scan_jobs（本模块幂等建表，不改 db.rs）：
//! 每 AppState 一份 DB 天然隔离，取消经 cancel_requested 列传递，
//! 完成后保留 3600s（对齐原版 BMSCANTTL）。

use crate::ctrl::CtrlError;
use crate::db::now_ts;
use crate::device_routes::ClientIp;
use crate::devices::{
    base_url, derived_status_with_window, parse_stat_update, redact_sensitive_text,
    sim_availability, StatUpdate,
};
use crate::error::{ApiError, ApiResult};
use crate::{auth, platform, AppState};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, MutexGuard};
use std::time::{Duration, Instant};

/// 单次扫描主机数上限（对齐原版 CIDRFALLBACKLIMIT=1024；原版截断，
/// 此处超限明确 400，不静默少扫）。
pub const MAX_SCAN_HOSTS: usize = 1024;
/// 扫描并发上限（任务定版 ≤32；原版共享池 64 无扫描专用上限）。
pub const MAX_SCAN_CONCURRENCY: usize = 32;
pub const DEFAULT_SCAN_CONCURRENCY: usize = 16;
/// 给无线设备留出连接时间。每次请求仍可设置 50 至 2000ms。
pub const DEFAULT_TCP_TIMEOUT_MS: u64 = 600;
/// 同一时刻扫描任务数上限（contract F-16 定版：只允许一个，第二个 409）。
pub const MAX_ACTIVE_SCANS: i64 = 1;
/// 扫描启动限流：每客户端 IP 6 次/60s（原版无限流）。
pub const SCAN_RATE_LIMIT: i64 = 6;
pub const SCAN_RATE_PERIOD_SECS: i64 = 60;
/// 扫描总时长上限（秒）：超时停止探测，已发现设备照常落库，状态 error。
pub const MAX_SCAN_DURATION_SECS: u64 = 240;
/// 扫描任务完成后保留秒数（对齐原版 BMSCANTTL=3600）。
pub const SCAN_TTL_SECS: i64 = 3600;
/// 批量删除上限（任务定版 64；原版无上限，修 F-11）。
pub const BATCH_DELETE_MAX: usize = 64;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/scan/start", post(scan_start))
        .route("/api/scan/active", get(scan_active))
        .route("/api/scan/status/{scan_id}", get(scan_status))
        .route("/api/scan/cancel/{scan_id}", post(scan_cancel))
        .route("/api/devices/groups", get(device_groups))
        .route("/api/numbers", get(numbers))
        .route("/api/devices/{id}/alias", post(set_alias))
        .route("/api/devices/{id}/group", post(set_group))
        .route("/api/devices/{id}", delete(delete_device))
        .route("/api/devices/batch/delete", post(batch_delete))
}

// ---------- 通用 helper（风格对齐 device_routes.rs） ----------

fn db_err(_: rusqlite::Error) -> ApiError {
    ApiError::internal("服务器内部错误")
}

fn json_ok(body: Value) -> Response {
    (StatusCode::OK, Json(body)).into_response()
}

fn audit(state: &AppState, action: &str, device_id: Option<i64>, ip: &str, detail: &str) {
    // record_audit 签名冻结（platform.rs）；detail 先脱敏截断，
    // 调用方不得传入扫描凭据/token。
    let detail: String = redact_sensitive_text(detail).chars().take(512).collect();
    platform::record_audit(state, action, device_id, ip, &detail);
}

fn parse_body(body: &Bytes) -> ApiResult<Value> {
    if body.is_empty() {
        return Ok(json!({}));
    }
    let value: Value =
        serde_json::from_slice(body).map_err(|_| ApiError::bad_request("请求体格式错误"))?;
    if !value.is_object() {
        return Err(ApiError::bad_request("请求体格式错误"));
    }
    Ok(value)
}

fn parse_id(raw: &str) -> ApiResult<i64> {
    raw.trim()
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| ApiError::bad_request("设备 id 不合法"))
}

fn opt_string(body: &Value, key: &str) -> ApiResult<Option<String>> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(ApiError::bad_request("请求体格式错误")),
    }
}

fn opt_i64(body: &Value, key: &str) -> ApiResult<Option<i64>> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or_else(|| ApiError::bad_request("请求体格式错误")),
    }
}

fn query_params(uri: &Uri) -> Vec<(String, String)> {
    let Some(q) = uri.query() else {
        return Vec::new();
    };
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (crate::ctrl::pct_decode(k), crate::ctrl::pct_decode(v))
        })
        .collect()
}

fn query_get<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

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

fn db_lock(state: &AppState) -> ApiResult<MutexGuard<'_, rusqlite::Connection>> {
    Ok(state.db.lock_conn())
}

fn has_control(s: &str) -> bool {
    s.chars().any(|c| c.is_control())
}

// ---------- CIDR 校验 ----------

struct CidrSpec {
    network: u32,
    prefix: u8,
    normalized: String,
    total: usize,
}

fn host_count(prefix: u8) -> usize {
    match prefix {
        32 => 1,
        31 => 2,
        p => (1usize << (32 - p)) - 2,
    }
}

fn mask(prefix: u8) -> u32 {
    if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    }
}

/// 校验网段范围：整段必须落在 RFC1918 私网内（回环段仅 dev 放行）。
fn validate_network(network: u32, prefix: u8, allow_loopback: bool) -> ApiResult<CidrSpec> {
    let normalized = format!("{}/{}", Ipv4Addr::from(network), prefix);
    let first = Ipv4Addr::from(network);
    let last = Ipv4Addr::from(network | !mask(prefix));
    let is_loopback_range = first.is_loopback() && last.is_loopback();
    if is_loopback_range {
        if !allow_loopback {
            return Err(ApiError::bad_request(
                "回环网段仅在 BMDEVALLOWLOOPBACK=1 开发模式允许扫描",
            ));
        }
    } else if !(first.is_private() && last.is_private()) {
        return Err(ApiError::bad_request(format!(
            "网段不在私网范围内：扫描仅允许 RFC1918 私网 IPv4 CIDR（10/8、172.16/12、192.168/16），拒绝公网网段 {normalized}"
        )));
    }
    let total = host_count(prefix);
    if total > MAX_SCAN_HOSTS {
        return Err(ApiError::bad_request(format!(
            "网段主机数 {total} 超过上限 {MAX_SCAN_HOSTS}，请缩小网段（建议 /22 或更小）"
        )));
    }
    Ok(CidrSpec {
        network,
        prefix,
        normalized,
        total,
    })
}

/// 解析原版字段形态：CIDR（192.168.1.0/24、主机位可非零按原版
/// strict=False 归一化）、裸 IPv4（/32）、点分掩码（/255.255.255.0）。
/// 域名/IPv6/公网明确拒绝并说明原因。
fn parse_cidr(raw: &str, allow_loopback: bool) -> ApiResult<CidrSpec> {
    let raw = raw.trim();
    if raw.contains(':') {
        return Err(ApiError::bad_request(
            "不支持 IPv6 网段扫描：扫描仅支持 IPv4 私网 CIDR（IPv6 设备可通过已入库的方括号 base_url 访问）",
        ));
    }
    let invalid = || {
        let shown: String = raw.chars().take(64).collect();
        ApiError::bad_request(format!(
            "无效的网段: {shown}，请输入 IPv4 CIDR（如 192.168.1.0/24），不接受域名"
        ))
    };
    let (ip_part, prefix) = match raw.split_once('/') {
        None => (raw, 32u8),
        Some((ip, p)) => {
            let p = p.trim();
            let prefix = if p.contains('.') {
                // 点分掩码形态（原版 ip_network 接受）
                let m: Ipv4Addr = p.parse().map_err(|_| invalid())?;
                let bits = u32::from(m);
                let ones = bits.count_ones() as u8;
                if mask(ones) != bits {
                    return Err(invalid());
                }
                ones
            } else {
                p.parse::<u8>().map_err(|_| invalid())?
            };
            if prefix > 32 {
                return Err(invalid());
            }
            (ip.trim(), prefix)
        }
    };
    let ip: Ipv4Addr = ip_part.parse().map_err(|_| invalid())?;
    let network = u32::from(ip) & mask(prefix);
    validate_network(network, prefix, allow_loopback)
}

/// 部署配置和自动推荐复用扫描边界，不接受仅用于开发的回环目标。
pub(crate) fn private_scan_cidr(raw: &str) -> Result<String, String> {
    parse_cidr(raw, false)
        .map(|spec| spec.normalized)
        .map_err(|err| err.detail)
}

fn enumerate_hosts(spec: &CidrSpec) -> Vec<Ipv4Addr> {
    match spec.prefix {
        32 => vec![Ipv4Addr::from(spec.network)],
        31 => vec![
            Ipv4Addr::from(spec.network),
            Ipv4Addr::from(spec.network + 1),
        ],
        p => {
            let count = (1u32 << (32 - p)) - 2;
            (1..=count)
                .map(|i| Ipv4Addr::from(spec.network + i))
                .collect()
        }
    }
}

// ---------- 扫描任务表 ----------

// 仅记录每类总数。设备应答、错误文本和扫描凭据不进入任务表。
#[derive(Clone, Default, serde::Deserialize, serde::Serialize)]
struct FailureCounts {
    unreachable: u32,
    timeout: u32,
    unrecognized: u32,
    auth_failed: u32,
    other: u32,
}

impl FailureCounts {
    fn record(&mut self, reason: ProbeFailure) {
        match reason {
            ProbeFailure::Unreachable => self.unreachable += 1,
            ProbeFailure::Timeout => self.timeout += 1,
            ProbeFailure::Unrecognized => self.unrecognized += 1,
            ProbeFailure::AuthFailed => self.auth_failed += 1,
            ProbeFailure::Other => self.other += 1,
        }
    }

    fn total(&self) -> i64 {
        i64::from(self.unreachable)
            + i64::from(self.timeout)
            + i64::from(self.unrecognized)
            + i64::from(self.auth_failed)
            + i64::from(self.other)
    }

    fn from_stored(raw: &str, failed: u32) -> Self {
        // 旧任务只有 failed。保留总数，不能推断旧任务的失败原因。
        serde_json::from_str::<Self>(raw)
            .ok()
            .filter(|counts| counts.total() == i64::from(failed))
            .unwrap_or(Self {
                other: failed,
                ..Self::default()
            })
    }
}

#[derive(Clone)]
struct ScanJob {
    scan_id: String,
    status: String,
    progress: String,
    cidr: String,
    total: i64,
    probed: i64,
    found: i64,
    failure_reasons: FailureCounts,
    save_failed: i64,
    devices: Value,
    created_at: i64,
    finished_at: i64,
}

fn ensure_scan_table(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS scan_jobs (
             scan_id TEXT PRIMARY KEY,
             status TEXT NOT NULL DEFAULT 'running',
             progress TEXT NOT NULL DEFAULT '',
             cidr TEXT NOT NULL DEFAULT '',
             total INTEGER NOT NULL DEFAULT 0,
             probed INTEGER NOT NULL DEFAULT 0,
             found INTEGER NOT NULL DEFAULT 0,
             failed INTEGER NOT NULL DEFAULT 0,
             save_failed INTEGER NOT NULL DEFAULT 0,
             devices_json TEXT NOT NULL DEFAULT '[]',
             cancel_requested INTEGER NOT NULL DEFAULT 0,
             created_at INTEGER NOT NULL DEFAULT 0,
             finished_at INTEGER NOT NULL DEFAULT 0,
             failure_reasons_json TEXT NOT NULL DEFAULT '{}'
         );",
    )
    .map_err(|e| e.to_string())?;
    let has_reasons: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('scan_jobs') WHERE name='failure_reasons_json')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if !has_reasons {
        conn.execute(
            "ALTER TABLE scan_jobs ADD COLUMN failure_reasons_json TEXT NOT NULL DEFAULT '{}'",
            [],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// A scan worker exists only inside the current process. On startup, mark
/// unfinished records from the previous process terminal without reusing
/// credentials, rerunning discovery, or deleting already saved devices.
pub(crate) fn recover_interrupted(conn: &rusqlite::Connection) -> Result<(), String> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='scan_jobs')",
        [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if !exists { return Ok(()); }
    ensure_scan_table(conn)?;
    conn.execute(
        "UPDATE scan_jobs SET status='error',
         progress=CASE WHEN status='saving' THEN printf(
           '服务重启：已发现 %d 台，已保存 %d 台；剩余设备未保存',
           found, CASE WHEN json_valid(devices_json) THEN json_array_length(devices_json) ELSE 0 END)
         ELSE '服务重启，扫描任务已中断；请重新开始扫描' END,
         finished_at=?1 WHERE status IN ('running','saving')",
         [now_ts()]).map_err(|e|e.to_string())?;
    Ok(())
}

/// 清理过期任务（完成后保留 SCAN_TTL_SECS）与僵死 running 任务
/// （进程中断遗留，超总时长上限仍 running 的标记 error，避免永久占位）。
fn cleanup_scan_jobs(conn: &rusqlite::Connection) {
    let now = now_ts();
    let _ = conn.execute(
        "DELETE FROM scan_jobs WHERE finished_at>0 AND finished_at<?1",
        params![now - SCAN_TTL_SECS],
    );
    let _ = conn.execute(
        "UPDATE scan_jobs SET status='error', \
         progress=CASE WHEN status='saving' THEN printf(
           '扫描保存超时：已发现 %d 台，已保存 %d 台；剩余设备未保存',
           found, CASE WHEN json_valid(devices_json) THEN json_array_length(devices_json) ELSE 0 END)
         ELSE '扫描任务超时未完成（进程中断或超总时长上限）' END, finished_at=?1 \
         WHERE status IN ('running','saving') AND created_at<?2",
        params![now, now - (MAX_SCAN_DURATION_SECS as i64 + 120)],
    );
}

fn row_to_job(r: &rusqlite::Row<'_>) -> rusqlite::Result<ScanJob> {
    let devices_json: String = r.get(9)?;
    Ok(ScanJob {
        scan_id: r.get(0)?,
        status: r.get(1)?,
        progress: r.get(2)?,
        cidr: r.get(3)?,
        total: r.get(4)?,
        probed: r.get(5)?,
        found: r.get(6)?,
        failure_reasons: FailureCounts::from_stored(&r.get::<_, String>(12)?, r.get(7)?),
        save_failed: r.get(8)?,
        devices: serde_json::from_str(&devices_json).unwrap_or_else(|_| json!([])),
        created_at: r.get(10)?,
        finished_at: r.get(11)?,
    })
}

const JOB_COLS: &str =
    "scan_id,status,progress,cidr,total,probed,found,failed,save_failed,devices_json,created_at,finished_at,failure_reasons_json";

fn get_job(state: &AppState, scan_id: &str) -> ApiResult<Option<ScanJob>> {
    let conn = db_lock(state)?;
    ensure_scan_table(&conn).map_err(|_| ApiError::internal("服务器内部错误"))?;
    cleanup_scan_jobs(&conn);
    conn.query_row(
        &format!("SELECT {JOB_COLS} FROM scan_jobs WHERE scan_id=?1"),
        params![scan_id],
        row_to_job,
    )
    .optional()
    .map_err(|_| ApiError::internal("服务器内部错误"))
}

/// worker 持久化任务快照（不触碰 cancel_requested 列）。
fn persist_job(state: &AppState, job: &ScanJob) {
    let conn = state.db.lock_conn();
    // 任务只会在建表和迁移成功后创建，无需每批更新都检查表结构。
    if let Err(e) = conn.execute(
        "UPDATE scan_jobs SET status=?2,progress=?3,total=?4,probed=?5,found=?6,failed=?7,\
         save_failed=?8,devices_json=?9,finished_at=?10,failure_reasons_json=?11 \
         WHERE scan_id=?1 AND status IN ('running','saving')",
        params![
            job.scan_id,
            job.status,
            job.progress,
            job.total,
            job.probed,
            job.found,
            job.failure_reasons.total(),
            job.save_failed,
            job.devices.to_string(),
            job.finished_at,
            json!(job.failure_reasons).to_string(),
        ],
    ) {
        eprintln!("scan job persist failed scan_id={}: {e}", job.scan_id);
    }
}

fn job_to_json(job: &ScanJob) -> Value {
    json!({
        "scanId": job.scan_id,
        "status": job.status,
        "progress": job.progress,
        // 真实计数（任务定版字段）
        "total": job.total,
        "probed": job.probed,
        "found": job.found,
        "failed": job.failure_reasons.total(),
        "failure_reasons": job.failure_reasons,
        "save_failed": job.save_failed,
        // 原版兼容字段：scanned=真实已探测数（非原版 80 开放数冒充）
        "scanned": job.probed,
        "total_ips": job.total,
        "cidr": job.cidr,
        "devices": job.devices,
    })
}

// ---------- 探测 ----------

struct FoundDevice {
    ip: Ipv4Addr,
    /// stat/readcard 取到的真实 devId；None 时落库用 ip 占位并标注。
    dev_id: Option<String>,
    stat: StatUpdate,
}

enum ProbeOutcome {
    Found(Box<FoundDevice>),
    Failed(ProbeFailure),
    Aborted,
}

#[derive(Debug)]
enum ProbeFailure {
    Unreachable,
    Timeout,
    Unrecognized,
    AuthFailed,
    Other,
}

impl From<std::io::Error> for ProbeFailure {
    fn from(error: std::io::Error) -> Self {
        if error.kind() == std::io::ErrorKind::TimedOut {
            Self::Timeout
        } else {
            Self::Unreachable
        }
    }
}

impl From<CtrlError> for ProbeFailure {
    fn from(error: CtrlError) -> Self {
        match error {
            CtrlError::Timeout => Self::Timeout,
            CtrlError::Connect(_) => Self::Unreachable,
            CtrlError::AuthFailed(_)
            | CtrlError::Http {
                status: 401 | 403, ..
            } => Self::AuthFailed,
            _ => Self::Other,
        }
    }
}

/// 读 HTTP 响应头（至 \r\n\r\n 或上限/超时/EOF）。用 try_read 避免
/// 依赖 tokio io-util 特性。
async fn read_http_head(
    stream: &tokio::net::TcpStream,
    timeout: Duration,
) -> Result<String, ProbeFailure> {
    let deadline = Instant::now() + timeout;
    let mut buf: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            return Ok(String::from_utf8_lossy(&buf[..end]).into_owned());
        }
        if buf.len() >= 16 * 1024 {
            return Err(ProbeFailure::Unrecognized);
        }
        let remain = deadline
            .checked_duration_since(Instant::now())
            .ok_or(ProbeFailure::Timeout)?;
        tokio::time::timeout(remain, stream.readable())
            .await
            .map_err(|_| ProbeFailure::Timeout)??;
        match stream.try_read(&mut chunk) {
            Ok(0) => return Err(ProbeFailure::Unrecognized),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

/// 单主机探测：TCP 连通（指定单端口）→ GET /mgr Digest 指纹
/// （401 + realm=asyncesp，对齐原版 istargetdevice）→ ctrl 层
/// fetch_token 用传入凭据验证 → stat 取 devId/SIM（失败不否定
/// 已验证设备，devId 后续用 ip 占位标注）。
async fn probe_host(
    state: &AppState,
    ip: Ipv4Addr,
    port: u16,
    user: &str,
    password: &str,
    tcp_timeout: Duration,
) -> Result<Box<FoundDevice>, ProbeFailure> {
    let stream = tokio::time::timeout(tcp_timeout, tokio::net::TcpStream::connect((ip, port)))
        .await
        .map_err(|_| ProbeFailure::Timeout)??;
    // Digest 指纹（原版 D1）：无认证 GET /mgr 期望 401 + realm=asyncesp
    let req = format!("GET /mgr HTTP/1.1\r\nHost: {ip}:{port}\r\nConnection: close\r\n\r\n");
    let write_deadline = Instant::now() + tcp_timeout.max(Duration::from_millis(500));
    let mut written = 0usize;
    while written < req.len() {
        let remain = write_deadline
            .checked_duration_since(Instant::now())
            .ok_or(ProbeFailure::Timeout)?;
        tokio::time::timeout(remain, stream.writable())
            .await
            .map_err(|_| ProbeFailure::Timeout)??;
        match stream.try_write(&req.as_bytes()[written..]) {
            Ok(0) => return Err(ProbeFailure::Unreachable),
            Ok(n) => written += n,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(e) => return Err(e.into()),
        }
    }
    // 指纹应答超时对齐 ctrl 单请求超时（原版 BMHTTPTIMEOUT 量级）
    let head = read_http_head(&stream, state.ctrl.timeout).await?;
    drop(stream);
    let mut lines = head.lines();
    let status: u16 = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if status != 401 {
        return Err(ProbeFailure::Unrecognized);
    }
    let realm_ok = lines.any(|line| {
        let Some((name, value)) = line.split_once(':') else {
            return false;
        };
        name.trim().eq_ignore_ascii_case("www-authenticate")
            && crate::ctrl::parse_digest_challenge(value.trim())
                .map(|ch| ch.realm == "asyncesp")
                .unwrap_or(false)
    });
    if !realm_ok {
        return Err(ProbeFailure::Unrecognized);
    }

    // ctrl 层凭据验证（validate_base 私网白名单在此再次把关）
    let target = crate::ctrl::DeviceTarget {
        base_url: base_url(&ip.to_string(), port as i64),
        user: user.to_string(),
        password: password.to_string(),
        token: None,
    };
    let verify_timeout =
        (state.ctrl.timeout * 2 + Duration::from_secs(2)).min(Duration::from_secs(30));
    tokio::time::timeout(verify_timeout, state.ctrl.fetch_token(&target))
        .await
        .map_err(|_| ProbeFailure::Timeout)??;
    // stat 取 devId + SIM 回写字段；失败则 readcard 兜底取 devId，
    // 仍取不到用 ip 占位（落库时标注），不否定已验证设备。
    let mut dev_id: Option<String> = None;
    let mut stat = StatUpdate::default();
    if let Ok(Ok(outcome)) =
        tokio::time::timeout(verify_timeout, state.ctrl.call(&target, "stat", &[])).await
    {
        dev_id = crate::devices::extract_consistent_dev_id(&[&outcome.raw, &outcome.value]).map_err(|_| ProbeFailure::Unrecognized)?;
        stat = parse_stat_update(&outcome.value);
    }
    if dev_id.is_none() {
        if let Ok(Ok(outcome)) =
            tokio::time::timeout(verify_timeout, state.ctrl.call(&target, "readcard", &["1"])).await
        {
            dev_id = crate::devices::extract_consistent_dev_id(&[&outcome.raw, &outcome.value]).map_err(|_| ProbeFailure::Unrecognized)?;
        }
    }
    Ok(Box::new(FoundDevice { ip, dev_id, stat }))
}

/// 探测包装：取消/总时长到期时放弃在途探测（不计 probed，
/// 计数只反映已完成探测，语义真实）。
async fn probe_cancellable(
    state: Arc<AppState>,
    ip: Ipv4Addr,
    port: u16,
    user: String,
    password: String,
    tcp_timeout: Duration,
    cancel: Arc<AtomicBool>,
    deadline: Instant,
) -> ProbeOutcome {
    let fut = probe_host(&state, ip, port, &user, &password, tcp_timeout);
    tokio::pin!(fut);
    loop {
        tokio::select! {
            r = &mut fut => return match r {
                Ok(found) => ProbeOutcome::Found(found),
                Err(reason) => ProbeOutcome::Failed(reason),
            },
            _ = tokio::time::sleep(Duration::from_millis(100)) => {
                if cancel.load(Ordering::SeqCst) || Instant::now() >= deadline {
                    return ProbeOutcome::Aborted;
                }
            }
        }
    }
}

// ---------- 落库 upsert ----------

fn read_arp_table() -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Ok(text) = std::fs::read_to_string("/proc/net/arp") {
        for line in text.lines().skip(1) {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 4 {
                let mac = parts[3].trim().to_ascii_uppercase();
                if mac.contains(':') && mac != "00:00:00:00:00:00" {
                    out.insert(parts[0].trim().to_string(), mac);
                }
            }
        }
    }
    out
}

struct ExistingDevice {
    id: i64,
    instance_id: String,
    dev_id: String,
    grp: String,
    ip: String,
    port: i64,
    mac: String,
    user: String,
    passwd: String,
    identity_conflict: bool,
}

fn find_existing(
    conn: &rusqlite::Connection,
    where_sql: &str,
    arg: &str,
) -> Result<Option<ExistingDevice>, String> {
    conn.query_row(
        &format!(
            "SELECT id,COALESCE(instance_id,''),COALESCE(devId,''),COALESCE(grp,'auto'),ip,COALESCE(port,80),\
             COALESCE(mac,''),COALESCE(user,''),COALESCE(passwd,''),COALESCE(last_seen_source,'') \
             FROM devices WHERE {where_sql}"
        ),
        params![arg],
        |r| {
            Ok(ExistingDevice {
                id: r.get(0)?,
                instance_id: r.get(1)?,
                dev_id: r.get(2)?,
                grp: r.get(3)?,
                ip: r.get(4)?,
                port: r.get(5)?,
                mac: r.get(6)?,
                user: r.get(7)?,
                passwd: r.get(8)?,
                identity_conflict: r.get::<_,String>(9)? == crate::devices::IDENTITY_CONFLICT,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

static STALE_SEQ: AtomicU64 = AtomicU64::new(0);

fn is_default_cred(user: &str, passwd: &str) -> bool {
    user.trim() == "admin" && passwd == "admin"
}

/// 保存一台已验证设备。返回 (id, 展示 devId, 是否 ip 占位)。
/// instance_id：新登记生成新值；有身份佐证（本次 devId 与旧行
/// 一致，或 ARP MAC 与旧行一致）的重扫不变。
/// v5.2.1 P0-2 fail-closed：仅靠 IP 匹配且无 devId/MAC 佐证
/// （含跨网段无 ARP、本次无 devId、旧行 devId 为占位等），或
/// 硬件身份明确冲突时，视为身份未确认的新硬件沿用旧行：轮换
/// instance_id 使旧预览失效、identity_unconfirmed 置 1（有新
/// devId 时为 0），且不继承旧 alias/group/devId/mac/凭据/SIM。
/// 凭据规则（有佐证时）：扫描凭据为默认 admin/admin 且已存为
/// 非默认凭据则保留已存凭据；非默认扫描凭据更新落库。
/// P1-2：落库前按候选行 id 取共享 per-device 锁（与配置写入/
/// 转发/删除同一注册表），锁内重新匹配；匹配行变化则重试。
async fn save_found(
    state: &AppState,
    scan_id: &str,
    found: &FoundDevice,
    port: u16,
    group: Option<&str>,
    user: &str,
    password: &str,
    arp: &HashMap<String, String>,
) -> Result<(i64, String, bool), SaveFoundError> {
    for _ in 0..3 {
        let candidate_ids = peek_candidate_ids(state, found, arp)?;
        let mut guards = Vec::with_capacity(candidate_ids.len());
        for id in &candidate_ids {
            guards.push(crate::db::device_write_lock(*id).lock_owned().await);
        }
        match save_found_locked(
            state,
            scan_id,
            found,
            port,
            group,
            user,
            password,
            arp,
            &candidate_ids,
        ) {
            Ok(r) => return Ok(r),
            Err(SaveFoundError::Retry) => continue,
            Err(other) => return Err(other),
        }
    }
    Err("扫描落库身份竞态重试超限，请重新扫描".to_string().into())
}

enum SaveFoundError {
    JobEnded,
    /// 锁内匹配到的行不在已锁候选内（等待期间被删/替换），重试
    Retry,
    Msg(String),
}

impl From<String> for SaveFoundError {
    fn from(e: String) -> Self {
        SaveFoundError::Msg(e)
    }
}

/// 只读预查本次落库可能触及的行 id（匹配行 + DHCP 换 IP 时占用
/// 目标 IP 的其它行），供 save_found 先取 per-device 锁。
fn peek_candidate_ids(
    state: &AppState,
    found: &FoundDevice,
    arp: &HashMap<String, String>,
) -> Result<Vec<i64>, String> {
    let ip_s = found.ip.to_string();
    let arp_mac = arp.get(&ip_s).cloned();
    let conn = state.db.lock_conn();
    let mut existing: Option<ExistingDevice> = None;
    if let Some(dev_id) = &found.dev_id {
        existing = find_existing(&conn, "devId=?1", dev_id)?;
    }
    if existing.is_none() {
        if let Some(mac) = &arp_mac {
            existing = find_existing(&conn, "UPPER(COALESCE(mac,''))=?1", mac)?;
        }
    }
    if existing.is_none() {
        existing = find_existing(&conn, "ip=?1", &ip_s)?;
    }
    let mut ids: Vec<i64> = Vec::new();
    if let Some(ex) = &existing {
        ids.push(ex.id);
        if ex.ip != ip_s {
            if let Some(other) = find_existing(&conn, "ip=?1", &ip_s)? {
                if other.id != ex.id {
                    ids.push(other.id);
                }
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

fn save_found_locked(
    state: &AppState,
    scan_id: &str,
    found: &FoundDevice,
    port: u16,
    group: Option<&str>,
    user: &str,
    password: &str,
    arp: &HashMap<String, String>,
    locked_ids: &[i64],
) -> Result<(i64, String, bool), SaveFoundError> {
    let ip_s = found.ip.to_string();
    let arp_mac = arp.get(&ip_s).cloned();
    let mut clear_token_target: Option<crate::ctrl::DeviceTarget> = None;
    let result = {
        let mut db = state.db.lock_conn();
        // The task can expire while this worker waits for a device write lock.
        // Verify ownership within the SQLite write transaction, after that wait.
        let conn = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        if !scan_is_saving(&conn, scan_id).map_err(|e| e.to_string())? {
            return Err(SaveFoundError::JobEnded);
        }
        // 匹配顺序对齐原版 upsert：devId -> mac -> ip
        let mut existing: Option<ExistingDevice> = None;
        if let Some(dev_id) = &found.dev_id {
            existing = find_existing(&conn, "devId=?1", dev_id)?;
        }
        if existing.is_none() {
            if let Some(mac) = &arp_mac {
                existing = find_existing(&conn, "UPPER(COALESCE(mac,''))=?1", mac)?;
            }
        }
        if existing.is_none() {
            existing = find_existing(&conn, "ip=?1", &ip_s)?;
        }
        // P1-2：锁内匹配行必须在已锁候选内，否则等待期间行集已变，
        // 放弃本次（未写任何数据）由外层重新预查+取锁重试。
        if let Some(ex) = &existing {
            if !locked_ids.contains(&ex.id) {
                return Err(SaveFoundError::Retry);
            }
        }

        // P0-2 身份佐证判定：devId 一致或 ARP MAC 与旧行一致才算
        // 同一硬件延续；仅 IP 命中（无佐证）或 devId 明确冲突 ->
        // identity_reset（轮换 instance、不继承旧身份字段）。
        let (identity_reset, identity_unconfirmed) = match &existing {
            Some(ex) => {
                let dev_id_confirmed = match &found.dev_id {
                    Some(d) => !d.trim().is_empty() && &ex.dev_id == d,
                    None => false,
                };
                let dev_id_conflict = match &found.dev_id {
                    Some(d) => !ex.dev_id.is_empty() && ex.dev_id != ex.ip && &ex.dev_id != d,
                    None => false,
                };
                let mac_confirmed = match &arp_mac {
                    Some(m) => !ex.mac.is_empty() && ex.mac.eq_ignore_ascii_case(m),
                    None => false,
                };
                let reset = dev_id_conflict || (ex.identity_conflict && !dev_id_confirmed) || !(dev_id_confirmed || mac_confirmed);
                // 有新 devId 时新身份本身已确认（只是不继承旧行）；
                // 无 devId 且无佐证 -> 身份未确认标记。
                let unconfirmed = reset && found.dev_id.is_none();
                (reset, unconfirmed)
            }
            None => (false, found.dev_id.is_none()),
        };

        // DHCP 换 IP：目标 IP 被其它行占用时先释放（原版 __stale_ 语义）
        if let Some(ex) = &existing {
            if ex.ip != ip_s {
                if let Some(other) = find_existing(&conn, "ip=?1", &ip_s)? {
                    if other.id != ex.id && !locked_ids.contains(&other.id) {
                        return Err(SaveFoundError::Retry);
                    }
                    if other.id != ex.id {
                        let stale = format!(
                            "__stale_{}_{}_{}",
                            other.id,
                            now_ts(),
                            STALE_SEQ.fetch_add(1, Ordering::SeqCst)
                        );
                        conn.execute(
                            "UPDATE devices SET ip=?2 WHERE id=?1",
                            params![other.id, stale],
                        )
                        .map_err(|e| e.to_string())?;
                    }
                }
            }
        }

        let grp = match group {
            Some(g) if !g.trim().is_empty() => g.trim().to_string(),
            // P0-2：身份重置不继承旧 group（扫描显式指定除外）
            _ if identity_reset => "auto".to_string(),
            _ => existing
                .as_ref()
                .map(|e| {
                    if e.grp.trim().is_empty() {
                        "auto".to_string()
                    } else {
                        e.grp.clone()
                    }
                })
                .unwrap_or_else(|| "auto".to_string()),
        };
        // devId：真实值优先；已存真实值保留；否则 ip 占位（标注）
        let (dev_id_store, placeholder): (Option<String>, bool) =
            if let Some(dev_id) = &found.dev_id {
                (Some(dev_id.clone()), false)
            } else if let Some(ex) = &existing {
                if !identity_reset && !ex.dev_id.is_empty() && ex.dev_id != ex.ip {
                    (Some(ex.dev_id.clone()), false)
                } else {
                    (Some(ip_s.clone()), true)
                }
            } else {
                (Some(ip_s.clone()), true)
            };
        // 占位 devId 与其它行冲突时宁可存空（展示仍用 ip 占位标注）
        let dev_id_store = match &dev_id_store {
            Some(d) if placeholder => {
                let owner: Option<i64> = conn
                    .query_row("SELECT id FROM devices WHERE devId=?1", params![d], |r| {
                        r.get(0)
                    })
                    .optional()
                    .map_err(|e| e.to_string())?;
                match (owner, &existing) {
                    (Some(oid), Some(ex)) if oid != ex.id => None,
                    (Some(_), None) => None,
                    _ => dev_id_store.clone(),
                }
            }
            _ => dev_id_store.clone(),
        };
        let display_dev_id = dev_id_store.clone().unwrap_or_else(|| ip_s.clone());

        // MAC：ARP 取到且未被其它行占用才更新，否则保留已存
        let mac_store: Option<String> = match (&arp_mac, &existing) {
            (Some(mac), ex) => {
                let owner: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM devices WHERE UPPER(COALESCE(mac,''))=?1",
                        params![mac],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
                match (owner, ex) {
                    (Some(oid), Some(e)) if oid != e.id => {
                        if identity_reset || e.mac.is_empty() {
                            None
                        } else {
                            Some(e.mac.clone())
                        }
                    }
                    (Some(_), None) => None,
                    _ => Some(mac.clone()),
                }
            }
            (None, Some(ex)) => {
                if identity_reset || ex.mac.is_empty() {
                    None
                } else {
                    Some(ex.mac.clone())
                }
            }
            (None, None) => None,
        };

        let now = now_ts();
        let st = &found.stat;
        let saved: Result<_, SaveFoundError> = match &existing {
            Some(ex) => {
                // 凭据不覆盖规则（见函数头）
                let keep_existing_cred = !identity_reset
                    && is_default_cred(user, password)
                    && !is_default_cred(&ex.user, &ex.passwd)
                    && !(ex.user.trim().is_empty() && ex.passwd.trim().is_empty());
                let (store_user, store_pass) = if keep_existing_cred {
                    (ex.user.clone(), ex.passwd.clone())
                } else {
                    (user.to_string(), password.to_string())
                };
                let cred_changed = store_user != ex.user || store_pass != ex.passwd;
                let addr_changed = ex.ip != ip_s || ex.port != port as i64;
                if cred_changed || addr_changed {
                    clear_token_target = Some(crate::ctrl::DeviceTarget {
                        base_url: base_url(&ex.ip, ex.port),
                        user: ex.user.clone(),
                        password: ex.passwd.clone(),
                        token: None,
                    });
                }
                // P0-2：identity_reset（无佐证/冲突）必轮换 instance，
                // 使旧预览/确认集失效；旧 instance 为空也补生成。
                let rotate_instance = identity_reset || ex.instance_id.trim().is_empty();
                let instance_store = if rotate_instance {
                    crate::db::new_instance_id()
                } else {
                    ex.instance_id.clone()
                };
                conn.execute(
                    "UPDATE devices SET devId=?2,grp=?3,ip=?4,port=?5,mac=?6,user=?7,passwd=?8,\
                     status='online',lastSeen=?9,last_seen_source='scan',\
                     sim1number=CASE WHEN ?26 THEN COALESCE(?10,'') ELSE COALESCE(?10,sim1number) END,\
                     sim1operator=CASE WHEN ?26 THEN COALESCE(?11,'') ELSE COALESCE(?11,sim1operator) END,\
                     sim1signal=CASE WHEN ?26 THEN COALESCE(?12,0) ELSE COALESCE(?12,sim1signal) END,\
                     sim2number=CASE WHEN ?26 THEN COALESCE(?13,'') ELSE COALESCE(?13,sim2number) END,\
                     sim2operator=CASE WHEN ?26 THEN COALESCE(?14,'') ELSE COALESCE(?14,sim2operator) END,\
                     sim2signal=CASE WHEN ?26 THEN COALESCE(?15,0) ELSE COALESCE(?15,sim2signal) END,\
                     firmware_version=CASE WHEN ?26 THEN COALESCE(?16,'') ELSE COALESCE(?16,firmware_version) END,\
                     token=CASE WHEN ?17 THEN '' ELSE token END,\
                     instance_id=?18,\
                     sim1_status=CASE WHEN ?26 THEN COALESCE(?19,'') ELSE COALESCE(?19,sim1_status) END,\
                     sim1_plmn=CASE WHEN ?26 THEN COALESCE(?20,'') ELSE COALESCE(?20,sim1_plmn) END,\
                     sim2_status=CASE WHEN ?26 THEN COALESCE(?21,'') ELSE COALESCE(?21,sim2_status) END,\
                     sim2_plmn=CASE WHEN ?26 THEN COALESCE(?22,'') ELSE COALESCE(?22,sim2_plmn) END,\
                     model=CASE WHEN ?26 THEN COALESCE(?23,'') ELSE COALESCE(?23,model) END,\
                     current_wifi=CASE WHEN ?26 THEN COALESCE(?24,'') WHEN ?24 IS NOT NULL THEN ?24 ELSE current_wifi END,\
                     wifi_signal=CASE WHEN ?26 THEN COALESCE(?25,0) ELSE COALESCE(?25,wifi_signal) END,\
                     alias=CASE WHEN ?26 THEN '' ELSE alias END,\
                     identity_unconfirmed=?27 \
                     WHERE id=?1",
                    params![
                        ex.id,
                        dev_id_store,
                        grp,
                        ip_s,
                        port as i64,
                        mac_store,
                        store_user,
                        store_pass,
                        now,
                        st.sim1number,
                        st.sim1operator,
                        st.sim1signal,
                        st.sim2number,
                        st.sim2operator,
                        st.sim2signal,
                        st.firmware_version,
                        cred_changed || addr_changed || identity_reset,
                        instance_store,
                        st.sim1_status,
                        st.sim1_plmn,
                        st.sim2_status,
                        st.sim2_plmn,
                        st.model,
                        st.current_wifi,
                        st.wifi_signal,
                        identity_reset,
                        identity_unconfirmed as i64,
                    ],
                )
                .map_err(|e| e.to_string())?;
                Ok((ex.id, display_dev_id, placeholder))
            }
            None => {
                conn.execute(
                    "INSERT INTO devices(devId,grp,ip,port,mac,user,passwd,status,lastSeen,\
                     sim1number,sim1operator,sim1signal,sim2number,sim2operator,sim2signal,\
                     token,firmware_version,alias,created,instance_id,\
                     sim1_status,sim1_plmn,sim2_status,sim2_plmn,model,current_wifi,wifi_signal,last_seen_source,identity_unconfirmed) \
                     VALUES(?1,?2,?3,?4,?5,?6,?7,'online',?8,?9,?10,?11,?12,?13,?14,'',?15,'',\
                     datetime('now','localtime'),?16,?17,?18,?19,?20,?21,?22,?23,'scan',?24)",
                    params![
                        dev_id_store,
                        grp,
                        ip_s,
                        port as i64,
                        mac_store,
                        user,
                        password,
                        now,
                        st.sim1number.clone().unwrap_or_default(),
                        st.sim1operator.clone().unwrap_or_default(),
                        st.sim1signal.unwrap_or(0),
                        st.sim2number.clone().unwrap_or_default(),
                        st.sim2operator.clone().unwrap_or_default(),
                        st.sim2signal.unwrap_or(0),
                        st.firmware_version.clone().unwrap_or_default(),
                        crate::db::new_instance_id(),
                        st.sim1_status.clone().unwrap_or_default(),
                        st.sim1_plmn.clone().unwrap_or_default(),
                        st.sim2_status.clone().unwrap_or_default(),
                        st.sim2_plmn.clone().unwrap_or_default(),
                        st.model.clone().unwrap_or_default(),
                        st.current_wifi.clone().unwrap_or_default(),
                        st.wifi_signal.unwrap_or(0),
                        identity_unconfirmed as i64,
                    ],
                )
                .map_err(|e| e.to_string())?;
                Ok((conn.last_insert_rowid(), display_dev_id, placeholder))
            }
        };
        let saved = saved?;
        record_saved_device(&conn, scan_id, &json!({
            "id": saved.0, "ip": ip_s, "devId": saved.1, "devIdPlaceholder": saved.2,
        })).map_err(|e| e.to_string())?;
        conn.commit().map_err(|e| e.to_string())?;
        Ok(saved)
    };
    if let Some(old_target) = clear_token_target {
        state.ctrl.clear_cached_token(&old_target);
    }
    result
}

// ---------- 扫描 worker 与路由 ----------

struct ScanParams {
    spec: CidrSpec,
    group: Option<String>,
    // 扫描凭据只在 worker 内存中，不落 scan_jobs/审计/日志
    user: String,
    password: String,
    port: u16,
    concurrency: usize,
    tcp_timeout_ms: u64,
    client_ip: String,
}

struct ScanPollGuard {
    finished: Arc<AtomicBool>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for ScanPollGuard {
    fn drop(&mut self) {
        self.finished.store(true, Ordering::SeqCst);
        self.handle.abort();
    }
}

async fn scan_worker(state: Arc<AppState>, mut job: ScanJob, params: ScanParams) {
    let hosts = enumerate_hosts(&params.spec);
    let cancel = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    // 取消监听：轮询 cancel_requested 列（100ms）；worker panic/退出或任务结束时兜底退出
    let _poll_guard = {
        let state = state.clone();
        let cancel = cancel.clone();
        let finished = finished.clone();
        let scan_id = job.scan_id.clone();
        let finished_poll = finished.clone();
        let handle = tokio::spawn(async move {
            while !finished_poll.load(Ordering::SeqCst) {
                {
                    let conn = state.db.lock_conn();
                    match conn
                        .query_row(
                            "SELECT cancel_requested, status FROM scan_jobs WHERE scan_id=?1",
                            params![scan_id],
                            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                        )
                        .optional()
                    {
                        Ok(Some((1, _))) => {
                            cancel.store(true, Ordering::SeqCst);
                            break;
                        }
                        Ok(Some((_, status))) if status != "running" => break,
                        Ok(None) => break,
                        _ => {}
                    }
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
        ScanPollGuard {
            finished: finished.clone(),
            handle,
        }
    };

    let deadline = Instant::now() + Duration::from_secs(MAX_SCAN_DURATION_SECS);
    let mut found_list: Vec<FoundDevice> = Vec::new();
    let mut timed_out = false;
    job.progress = format!("TCP 探测 {} 个 IP...", hosts.len());
    persist_job(&state, &job);

    for chunk in hosts.chunks(params.concurrency.max(1)) {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            break;
        }
        let mut handles = Vec::with_capacity(chunk.len());
        for ip in chunk {
            handles.push(tokio::spawn(probe_cancellable(
                state.clone(),
                *ip,
                params.port,
                params.user.clone(),
                params.password.clone(),
                Duration::from_millis(params.tcp_timeout_ms),
                cancel.clone(),
                deadline,
            )));
        }
        for handle in handles {
            match handle.await {
                Ok(ProbeOutcome::Found(found)) => {
                    job.probed += 1;
                    job.found += 1;
                    found_list.push(*found);
                }
                Ok(ProbeOutcome::Failed(reason)) => {
                    job.probed += 1;
                    job.failure_reasons.record(reason);
                }
                Ok(ProbeOutcome::Aborted) => {
                    // 取消/超时放弃的在途探测不计数（语义真实）
                }
                Err(_) => {
                    job.probed += 1;
                    job.failure_reasons.record(ProbeFailure::Other);
                }
            }
        }
        if Instant::now() >= deadline && job.probed < job.total {
            timed_out = true;
        }
        job.devices = Value::Array(
            found_list
                .iter()
                .map(|f| {
                    json!({
                        "ip": f.ip.to_string(),
                        "devId": f.dev_id.clone().unwrap_or_else(|| f.ip.to_string()),
                        "devIdPlaceholder": f.dev_id.is_none(),
                    })
                })
                .collect(),
        );
        job.progress = format!("已探测 {}/{}，发现 {} 台", job.probed, job.total, job.found);
        persist_job(&state, &job);
        if timed_out {
            break;
        }
    }
    // Serialize the last possible cancellation with entering the save phase.
    // An accepted request must count even if the polling watcher hasn't seen it.
    let boundary = (|| -> rusqlite::Result<Option<bool>> {
        let conn = state.db.lock_conn();
        begin_saving(&conn, &job.scan_id)
    })();
    finished.store(true, Ordering::SeqCst);
    let cancelled = match boundary {
        Ok(Some(cancelled)) => cancelled,
        Ok(None) => return,
        Err(e) => {
            eprintln!("scan save transition failed: {e}");
            job.status = "error".into();
            job.progress = "扫描结果无法进入保存阶段".into();
            job.finished_at = now_ts();
            persist_job(&state, &job);
            return;
        }
    };

    // 已取消/超时的任务仍保存已验证发现的设备。
    let arp = read_arp_table();
    let mut saved: Vec<Value> = Vec::new();
    let mut save_errors: Vec<String> = Vec::new();
    for found in &found_list {
        match save_found(
            &state,
            &job.scan_id,
            found,
            params.port,
            params.group.as_deref(),
            &params.user,
            &params.password,
            &arp,
        )
        .await
        {
            Ok((id, dev_id, placeholder)) => saved.push(json!({
                "id": id,
                "ip": found.ip.to_string(),
                "devId": dev_id,
                "devIdPlaceholder": placeholder,
            })),
            Err(SaveFoundError::JobEnded) => return,
            Err(SaveFoundError::Retry) => unreachable!("save_found consumes retry"),
            Err(SaveFoundError::Msg(e)) => {
                job.save_failed += 1;
                eprintln!(
                    "scan save_found failed (scan_id={} ip={}): {}",
                    job.scan_id,
                    found.ip,
                    redact_sensitive_text(&e)
                );
                if save_errors.len() < 3 {
                    let msg: String = redact_sensitive_text(&format!("{}: 保存失败", found.ip))
                        .chars()
                        .take(120)
                        .collect();
                    save_errors.push(msg);
                }
            }
        }
    }
    job.devices = Value::Array(saved);
    job.finished_at = now_ts();
    if cancelled {
        job.status = "cancelled".to_string();
        job.progress = format!(
            "扫描已取消：已探测 {}/{}，发现 {} 台，已保存 {} 台",
            job.probed,
            job.total,
            job.found,
            job.devices.as_array().map(|a| a.len()).unwrap_or(0)
        );
    } else if timed_out {
        job.status = "error".to_string();
        job.progress = format!(
            "扫描超总时长上限 {}s 已停止：已探测 {}/{}，发现 {} 台，已保存 {} 台",
            MAX_SCAN_DURATION_SECS,
            job.probed,
            job.total,
            job.found,
            job.devices.as_array().map(|a| a.len()).unwrap_or(0)
        );
    } else if job.save_failed > 0 {
        job.status = "error".to_string();
        let detail: String = redact_sensitive_text(&save_errors.join("；"))
            .chars()
            .take(120)
            .collect();
        job.progress = format!(
            "发现 {} 台，成功添加 {} 台，失败 {} 台：{}",
            job.found,
            job.devices.as_array().map(|a| a.len()).unwrap_or(0),
            job.save_failed,
            detail
        );
    } else {
        job.status = "done".to_string();
        job.progress = format!(
            "完成，发现 {} 台设备",
            job.devices.as_array().map(|a| a.len()).unwrap_or(0)
        );
    }
    persist_job(&state, &job);
    finished.store(true, Ordering::SeqCst);
    let action = match job.status.as_str() {
        "done" => "scan_done",
        "cancelled" => "scan_cancelled",
        _ => "scan_error",
    };
    audit(
        &state,
        action,
        None,
        &params.client_ip,
        &format!(
            "scan_id={} cidr={} total={} probed={} found={} failed={} save_failed={}",
            job.scan_id,
            job.cidr,
            job.total,
            job.probed,
            job.found,
            job.failure_reasons.total(),
            job.save_failed
        ),
    );
}

/// POST /api/scan/start {cidr?,group?,user?,password?,port?,concurrency?,timeout_ms?}
/// 字段形态对齐原版 ScanStartReq；port/concurrency/timeout_ms 为
/// 阶段2新增可选边界参数（默认 80/16/600ms，上限见模块头）。
async fn scan_start(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let client_ip = addr.0.clone();
    let body = parse_body(&body)?;
    let cidr_raw = opt_string(&body, "cidr")?;
    let group = match opt_string(&body, "group")? {
        Some(g) => {
            let g = g.trim().to_string();
            if g.chars().count() > 64 || has_control(&g) || g == "all" {
                return Err(ApiError::bad_request("group 过长或含非法字符"));
            }
            if g.is_empty() {
                None
            } else {
                Some(g)
            }
        }
        None => None,
    };
    // 保持空值回落，非空密码的首尾空格也参与设备认证。
    let user = opt_string(&body, "user")?
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "admin".to_string());
    let password = opt_string(&body, "password")?
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "admin".to_string());
    if user.chars().count() > 64 || has_control(&user) {
        return Err(ApiError::bad_request("user 过长或含非法字符"));
    }
    if password.chars().count() > 256 {
        return Err(ApiError::bad_request("password 过长"));
    }
    let port = opt_i64(&body, "port")?.unwrap_or(80);
    if !(1..=65535).contains(&port) {
        return Err(ApiError::bad_request("port 必须在 1-65535 之间"));
    }
    let concurrency = opt_i64(&body, "concurrency")?.unwrap_or(DEFAULT_SCAN_CONCURRENCY as i64);
    if concurrency < 1 || concurrency > MAX_SCAN_CONCURRENCY as i64 {
        return Err(ApiError::bad_request(format!(
            "concurrency 必须在 1-{MAX_SCAN_CONCURRENCY} 之间"
        )));
    }
    let timeout_ms = match opt_i64(&body, "timeout_ms")? {
        Some(v) => Some(v),
        None => opt_i64(&body, "tcp_timeout_ms")?,
    }
    .unwrap_or(DEFAULT_TCP_TIMEOUT_MS as i64);
    if !(50..=2000).contains(&timeout_ms) {
        return Err(ApiError::bad_request(
            "timeout_ms 必须在 50-2000 之间（单主机 TCP 超时）",
        ));
    }

    let allow_loopback = state.config.dev_allow_loopback;
    let spec = match cidr_raw.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(cidr) => parse_cidr(cidr, allow_loopback)?,
        None => {
            let setting = state.config.scan_cidr.clone();
            let cidr =
                tokio::task::spawn_blocking(move || crate::network::default_scan_target(&setting))
                    .await
                    .map_err(|_| ApiError::internal("自动识别网段失败，请手动指定设备内网地址"))?
                    .map_err(ApiError::bad_request)?;
            parse_cidr(&cidr, allow_loopback)?
        }
    };

    // 启动限流（fail-closed：DB 异常 500 不放行）
    let rate_key = if client_ip.is_empty() {
        "unknown".to_string()
    } else {
        client_ip.clone()
    };
    match platform::rate_check_and_add(
        &state,
        "scan_start",
        &rate_key,
        SCAN_RATE_LIMIT,
        SCAN_RATE_PERIOD_SECS,
    ) {
        Ok(true) => {}
        Ok(false) => {
            return Err(ApiError::too_many_requests("扫描启动过于频繁，请稍后再试"));
        }
        Err(_) => return Err(ApiError::internal("服务器内部错误")),
    }

    // 插入任务 + 同一时刻任务数上限（同一把锁内检查防竞态）
    let job = {
        let conn = db_lock(&state)?;
        ensure_scan_table(&conn).map_err(|_| ApiError::internal("服务器内部错误"))?;
        cleanup_scan_jobs(&conn);
        let active: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM scan_jobs WHERE status IN ('running','saving')",
                [],
                |r| r.get(0),
            )
            .map_err(|_| ApiError::internal("服务器内部错误"))?;
        if active >= MAX_ACTIVE_SCANS {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "已有扫描任务进行中，请等待完成或先取消",
            ));
        }
        let mut inserted: Option<ScanJob> = None;
        for _ in 0..3 {
            // 原版 scanId 为 12 位 hex
            let scan_id = auth::new_token().map_err(|_| ApiError::internal("服务器内部错误"))?
                [..12]
                .to_string();
            let job = ScanJob {
                scan_id: scan_id.clone(),
                status: "running".to_string(),
                progress: "扫描中...".to_string(),
                cidr: spec.normalized.clone(),
                total: spec.total as i64,
                probed: 0,
                found: 0,
                failure_reasons: FailureCounts::default(),
                save_failed: 0,
                devices: json!([]),
                created_at: now_ts(),
                finished_at: 0,
            };
            match conn.execute(
                "INSERT INTO scan_jobs(scan_id,status,progress,cidr,total,created_at) \
                 VALUES(?1,'running',?2,?3,?4,?5)",
                params![
                    job.scan_id,
                    job.progress,
                    job.cidr,
                    job.total,
                    job.created_at
                ],
            ) {
                Ok(_) => {
                    inserted = Some(job);
                    break;
                }
                Err(e) if e.to_string().contains("UNIQUE") => continue,
                Err(_) => return Err(ApiError::internal("服务器内部错误")),
            }
        }
        inserted.ok_or_else(|| ApiError::internal("服务器内部错误"))?
    };

    audit(
        &state,
        "scan_start",
        None,
        &client_ip,
        &format!(
            "scan_id={} cidr={} total={} port={} concurrency={}",
            job.scan_id, job.cidr, job.total, port, concurrency
        ),
    );
    let response = json!({
        "ok": true,
        "scanId": job.scan_id,
        "cidr": job.cidr,
        "total": job.total,
    });
    let params = ScanParams {
        spec,
        group,
        user,
        password,
        port: port as u16,
        concurrency: concurrency as usize,
        tcp_timeout_ms: timeout_ms as u64,
        client_ip,
    };
    tokio::spawn(scan_worker(state.clone(), job, params));
    Ok(json_ok(response))
}

/// GET /api/scan/status/{scan_id}（原版形态 + 真实计数，见模块头）
async fn scan_status(
    State(state): State<Arc<AppState>>,
    Path(scan_id): Path<String>,
) -> ApiResult<Response> {
    let job =
        get_job(&state, scan_id.trim())?.ok_or_else(|| ApiError::not_found("扫描任务不存在"))?;
    Ok(json_ok(job_to_json(&job)))
}

/// Restore the single active scan after reload, including the saving phase.
async fn scan_active(State(state): State<Arc<AppState>>) -> ApiResult<Response> {
    let conn = db_lock(&state)?;
    ensure_scan_table(&conn).map_err(|_| ApiError::internal("服务器内部错误"))?;
    cleanup_scan_jobs(&conn);
    let job = conn
        .query_row(
            &format!("SELECT {JOB_COLS} FROM scan_jobs WHERE status IN ('running','saving') ORDER BY created_at DESC LIMIT 1"),
            [],
            row_to_job,
        )
        .optional()
        .map_err(db_err)?;
    Ok(json_ok(json!({"ok": true, "job": job.as_ref().map(job_to_json)})))
}

// The progress snapshot must be committed with the device row. If cleanup
// wins before a later device, status still retains all prior committed results.
fn record_saved_device(conn: &rusqlite::Connection, scan_id: &str, saved: &Value) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE scan_jobs SET devices_json=json_insert(devices_json,'$[#]',json(?2))          WHERE scan_id=?1 AND status='saving'",
        params![scan_id, saved.to_string()],
    )?;
    Ok(())
}

fn scan_is_saving(conn: &rusqlite::Connection, scan_id: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM scan_jobs WHERE scan_id=?1 AND status='saving')",
        params![scan_id],
        |row| row.get(0),
    )
}

fn begin_saving(conn: &rusqlite::Connection, scan_id: &str) -> rusqlite::Result<Option<bool>> {
    conn.query_row(
        "UPDATE scan_jobs SET status='saving',progress='保存设备到数据库...',devices_json='[]' WHERE scan_id=?1 AND status='running' RETURNING cancel_requested",
        params![scan_id],
        |row| row.get::<_, bool>(0),
    )
    .optional()
}

fn request_scan_cancel(
    conn: &rusqlite::Connection,
    scan_id: &str,
) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "UPDATE scan_jobs SET cancel_requested=1 WHERE scan_id=?1 AND status='running' AND cancel_requested=0 RETURNING cidr",
        params![scan_id],
        |row| row.get(0),
    )
    .optional()
}

/// POST /api/scan/cancel/{scan_id}（刻意偏离新增，原版无取消）
async fn scan_cancel(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    Path(scan_id): Path<String>,
) -> ApiResult<Response> {
    let scan_id = scan_id.trim().to_string();
    let cidr = {
        let conn = db_lock(&state)?;
        let db_err = |_| ApiError::internal("服务器内部错误");
        ensure_scan_table(&conn).map_err(|_| ApiError::internal("服务器内部错误"))?;
        cleanup_scan_jobs(&conn);
        match request_scan_cancel(&conn, &scan_id).map_err(db_err)? {
            Some(cidr) => cidr,
            None => {
                let (status, requested): (String, bool) = conn
                    .query_row(
                        "SELECT status,cancel_requested FROM scan_jobs WHERE scan_id=?1",
                        params![scan_id],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()
                    .map_err(db_err)?
                    .ok_or_else(|| ApiError::not_found("扫描任务不存在"))?;
                return Ok(json_ok(json!({
                    "ok":true, "scanId":scan_id, "status":status,
                    "cancel_requested":status == "running" && requested,
                    "already_finished":status != "running" && status != "saving"
                })));
            }
        }
    };
    audit(
        &state,
        "scan_cancel",
        None,
        &addr.0,
        &format!("scan_id={scan_id} cidr={cidr}"),
    );
    Ok(json_ok(json!({
        "ok": true,
        "scanId": scan_id,
        "status": "running",
        "cancel_requested": true,
    })))
}

// ---------- groups / numbers ----------

/// GET /api/devices/groups -> {"items":[...]}（原版形态：非空 grp
/// 去重升序，不含合成项 all，前端自加）
async fn device_groups(State(state): State<Arc<AppState>>) -> ApiResult<Response> {
    let conn = db_lock(&state)?;
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT grp FROM devices \
             WHERE grp IS NOT NULL AND grp<>'' ORDER BY grp ASC",
        )
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|_| ApiError::internal("服务器内部错误"))?);
    }
    Ok(json_ok(json!({ "items": items })))
}

/// GET /api/numbers?page&page_size&q&group
/// 每台 sim1/sim2 号码非空各一行（原版形态）；q 匹配
/// number/operator/deviceName/ip/alias/devId（补 ip/alias 修 F-20，
/// 与前端占位符「搜索号码/设备/IP...」一致）；SQL 真分页 + total。
/// v5.1.1（复核 05）：每条增 sim_status（ok/nosim/offline/
/// noservice/pin/limited/unknown）、available（布尔，NOSIM/
/// 关机/离线为 false，历史号码保留展示但不得作发送候选）、
/// slot_status（原始卡槽状态）、plmn、instance_id。
async fn numbers(State(state): State<Arc<AppState>>, uri: Uri) -> ApiResult<Response> {
    let params = query_params(&uri);
    let page: i64 = match query_get(&params, "page") {
        None => 1,
        Some(v) => v
            .trim()
            .parse()
            .map_err(|_| ApiError::bad_request("参数 page 不合法"))?,
    };
    let page_size: i64 = match query_get(&params, "page_size") {
        None => 500,
        Some(v) => v
            .trim()
            .parse()
            .map_err(|_| ApiError::bad_request("参数 page_size 不合法"))?,
    };
    if page < 1 {
        return Err(ApiError::bad_request("page 必须 >= 1"));
    }
    if !(1..=1000).contains(&page_size) {
        return Err(ApiError::bad_request("page_size 必须在 1-1000 之间"));
    }
    // v5.1.1：发送卡服务端搜索用 keyword，兼容原 q（同值时取其一）。
    let q = query_get(&params, "keyword")
        .or_else(|| query_get(&params, "q"))
        .unwrap_or("")
        .trim()
        .to_string();
    let group = query_get(&params, "group").unwrap_or("").trim().to_string();
    if q.chars().count() > 128 {
        return Err(ApiError::bad_request("q 过长"));
    }
    if group.chars().count() > 64 {
        return Err(ApiError::bad_request("group 过长"));
    }

    const NUMS_CTE: &str = "WITH nums AS ( \
        SELECT id AS deviceId, COALESCE(NULLIF(devId,''),ip) AS deviceName, \
               ip, COALESCE(grp,'') AS grp, TRIM(sim1number) AS number, \
               COALESCE(sim1operator,'') AS operator, 1 AS slot, \
               COALESCE(alias,'') AS alias, COALESCE(devId,'') AS devId, \
               COALESCE(instance_id,'') AS instance_id, \
               COALESCE(sim1_status,'') AS slot_status, \
               COALESCE(sim1_plmn,'') AS plmn, COALESCE(lastSeen,0) AS lastSeen, COALESCE(last_seen_source,'') AS last_seen_source \
        FROM devices WHERE sim1number IS NOT NULL AND TRIM(sim1number)<>'' \
        UNION ALL \
        SELECT id, COALESCE(NULLIF(devId,''),ip), ip, COALESCE(grp,''), \
               TRIM(sim2number), COALESCE(sim2operator,''), 2, \
               COALESCE(alias,''), COALESCE(devId,''), \
               COALESCE(instance_id,''), COALESCE(sim2_status,''), \
               COALESCE(sim2_plmn,''), COALESCE(lastSeen,0), COALESCE(last_seen_source,'') \
        FROM devices WHERE sim2number IS NOT NULL AND TRIM(sim2number)<>'' \
    )";
    let mut where_sql = String::from(" WHERE 1=1");
    let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if !group.is_empty() && group != "all" {
        where_sql.push_str(" AND grp=?");
        args.push(Box::new(group.clone()));
    }
    if !q.is_empty() {
        let pattern = format!("%{}%", escape_like(&q));
        where_sql.push_str(
            " AND (LOWER(number) LIKE LOWER(?) ESCAPE '\\' \
             OR LOWER(operator) LIKE LOWER(?) ESCAPE '\\' \
             OR LOWER(deviceName) LIKE LOWER(?) ESCAPE '\\' \
             OR LOWER(ip) LIKE LOWER(?) ESCAPE '\\' \
             OR LOWER(alias) LIKE LOWER(?) ESCAPE '\\' \
             OR LOWER(devId) LIKE LOWER(?) ESCAPE '\\')",
        );
        for _ in 0..6 {
            args.push(Box::new(pattern.clone()));
        }
    }
    let arg_refs: Vec<&dyn rusqlite::ToSql> = args
        .iter()
        .map(|a| a.as_ref() as &dyn rusqlite::ToSql)
        .collect();
    let conn = db_lock(&state)?;
    let total: i64 = conn
        .query_row(
            &format!("{NUMS_CTE} SELECT COUNT(*) FROM nums{where_sql}"),
            rusqlite::params_from_iter(arg_refs.iter().copied()),
            |r| r.get(0),
        )
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let offset = (page - 1).saturating_mul(page_size);
    let mut stmt = conn
        .prepare(&format!(
            "{NUMS_CTE} SELECT deviceId,deviceName,ip,grp,number,operator,slot,alias, \
             instance_id,slot_status,plmn,lastSeen,last_seen_source \
             FROM nums{where_sql} ORDER BY deviceId ASC, slot ASC LIMIT ? OFFSET ?"
        ))
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(arg_refs.iter().copied().chain([
                &page_size as &dyn rusqlite::ToSql,
                &offset as &dyn rusqlite::ToSql,
            ])),
            |r| {
                let slot_status = r.get::<_, String>(9)?;
                let last_seen = r.get::<_, i64>(11)?;
                let ip: String = r.get(2)?;
                let online = !ip.starts_with("__stale_") && r.get::<_,String>(12)? != crate::devices::IDENTITY_CONFLICT && derived_status_with_window(
                    last_seen,
                    now_ts(),
                    state.config.heartbeat_window_secs,
                ) == "online";
                let (sim_status, available) = sim_availability(&slot_status, online);
                Ok(json!({
                    "deviceId": r.get::<_, i64>(0)?,
                    "instance_id": r.get::<_, String>(8)?,
                    "deviceName": r.get::<_, String>(1)?,
                    "ip": r.get::<_, String>(2)?,
                    "grp": r.get::<_, String>(3)?,
                    "number": r.get::<_, String>(4)?,
                    "operator": r.get::<_, String>(5)?,
                    "plmn": r.get::<_, String>(10)?,
                    "slot": r.get::<_, i64>(6)?,
                    "alias": r.get::<_, String>(7)?,
                    "slot_status": slot_status,
                    "sim_status": sim_status,
                    "available": available,
                }))
            },
        )
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|_| ApiError::internal("服务器内部错误"))?);
    }
    let pages = if total == 0 {
        0
    } else {
        (total + page_size - 1) / page_size
    };
    Ok(json_ok(json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
        "pages": pages,
    })))
}

// ---------- alias / group / delete ----------

// Bind metadata writes to the selected device, not a reusable numeric row id.
async fn write_metadata(
    state: &AppState,
    id: i64,
    expected: &str,
    value: &str,
    sql: &str,
) -> ApiResult<String> {
    let _guard = crate::db::device_write_lock(id).lock_owned().await;
    let conn = db_lock(state)?;
    let updated = conn.query_row(sql, params![id, expected, value], |r| r.get(0))
        .optional().map_err(db_err)?;
    if let Some(ip) = updated { return Ok(ip); }
    let exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM devices WHERE id=?1)", [id], |r| r.get(0)).map_err(db_err)?;
    if exists {
        Err(ApiError::new(StatusCode::CONFLICT, "设备身份已变化，未更新，请刷新并重新选择"))
    } else {
        Err(ApiError::not_found("Device not found"))
    }
}

/// POST /api/devices/{id}/alias {alias}（原版：strip 后 ≤24 字符，
/// 可设空串；补控制字符校验与审计）
async fn set_alias(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let id = parse_id(&id)?;
    let body = parse_body(&body)?;
    let alias = match body.get("alias") {
        Some(Value::String(s)) => s.trim().to_string(),
        _ => return Err(ApiError::bad_request("请求体格式错误")),
    };
    if alias.chars().count() > 24 {
        return Err(ApiError::bad_request("alias too long"));
    }
    if has_control(&alias) {
        return Err(ApiError::bad_request("alias 含非法字符"));
    }
    let expected = expected_instance(body.get("expected_instance_id").and_then(Value::as_str))?;
    let ip = write_metadata(&state, id, expected, &alias,
        "UPDATE devices SET alias=?3 WHERE id=?1 AND instance_id=?2 RETURNING ip").await?;
    audit(
        &state,
        "device_alias",
        Some(id),
        &addr.0,
        &format!("ip={ip} alias={alias}"),
    );
    Ok(json_ok(json!({ "ok": true, "id": id, "alias": alias })))
}

/// POST /api/devices/{id}/group {group}（原版：strip 后为空回填 auto；
/// 补 ≤64 字符/控制字符校验与审计）
async fn set_group(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let id = parse_id(&id)?;
    let body = parse_body(&body)?;
    let group_raw = match body.get("group") {
        Some(Value::String(s)) => s.trim().to_string(),
        _ => return Err(ApiError::bad_request("请求体格式错误")),
    };
    if group_raw.chars().count() > 64 {
        return Err(ApiError::bad_request("group too long"));
    }
    if has_control(&group_raw) {
        return Err(ApiError::bad_request("group 含非法字符"));
    }
    let group = if group_raw.is_empty() {
        "auto".to_string()
    } else {
        group_raw
    };
    if group == "all" {
        return Err(ApiError::bad_request("all 为全部分组保留名称，请使用其他名称"));
    }
    let expected = expected_instance(body.get("expected_instance_id").and_then(Value::as_str))?;
    let ip = write_metadata(&state, id, expected, &group,
        "UPDATE devices SET grp=?3 WHERE id=?1 AND instance_id=?2 RETURNING ip").await?;
    audit(
        &state,
        "device_group",
        Some(id),
        &addr.0,
        &format!("ip={ip} group={group}"),
    );
    Ok(json_ok(json!({ "ok": true, "id": id, "group": group })))
}

enum DeleteOutcome {
    Deleted(String),
    Missing,
    Replaced,
}

fn expected_instance(value: Option<&str>) -> ApiResult<&str> {
    value
        .filter(|s| !s.is_empty() && s.trim() == *s && !has_control(s))
        .ok_or_else(|| ApiError::bad_request("缺少有效设备标识，请刷新页面并重新选择"))
}

// 选择与确认之间可发生重扫。共用扫描/写入的设备锁，并把确认时的实例
// 直接作为删除条件。冲突时不得返回替换后设备的 IP，也不能改删新实例。
async fn delete_one(state: &AppState, id: i64, instance: &str) -> ApiResult<DeleteOutcome> {
    let _guard = crate::db::device_write_lock(id).lock_owned().await;
    let conn = db_lock(state)?;
    let ip: Option<String> = conn
        .query_row(
            "DELETE FROM devices WHERE id=?1 AND instance_id=?2 RETURNING ip",
            params![id, instance],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    if let Some(ip) = ip {
        return Ok(DeleteOutcome::Deleted(ip));
    }
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM devices WHERE id=?1)",
            [id],
            |r| r.get(0),
        )
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    Ok(if exists {
        DeleteOutcome::Replaced
    } else {
        DeleteOutcome::Missing
    })
}

const DEVICE_REPLACED: &str = "设备身份已变化，未删除，请刷新并重新选择";

/// DELETE /api/devices/{id}?expected_instance_id=...（不存在 404，已替换 409）
async fn delete_device(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    Path(id): Path<String>,
    uri: Uri,
) -> ApiResult<Response> {
    let id = parse_id(&id)?;
    let params = query_params(&uri);
    let mut bindings = params
        .iter()
        .filter(|(key, _)| key == "expected_instance_id");
    let expected = expected_instance(bindings.next().map(|(_, value)| value.as_str()))?;
    if bindings.next().is_some() {
        return Err(ApiError::bad_request("设备标识重复，请刷新页面并重新选择"));
    }
    match delete_one(&state, id, expected).await? {
        DeleteOutcome::Deleted(ip) => {
            audit(
                &state,
                "device_delete",
                Some(id),
                &addr.0,
                &format!("ip={ip} ok"),
            );
            Ok(json_ok(json!({ "ok": true, "id": id, "deleted": 1 })))
        }
        DeleteOutcome::Missing => Err(ApiError::not_found("Device not found")),
        DeleteOutcome::Replaced => {
            audit(&state, "device_delete", Some(id), &addr.0, DEVICE_REPLACED);
            Err(ApiError::new(StatusCode::CONFLICT, DEVICE_REPLACED))
        }
    }
}

/// POST /api/devices/batch/delete {device_ids:[int], expected_instances:{id:instance}, confirm:true}
/// v5.2.1 P1-1：必须带 confirm:true，无 confirm -> 400 零删除
/// （前端 D 路同步传 confirm）。{ok,deleted,results}：顶层 ok
/// 与 results 口径一致（全部成功才 true，全缺失/部分失败 false，
/// P1-8）；上限 64，去重保序。
async fn batch_delete(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_body(&body)?;
    if body.get("confirm") != Some(&Value::Bool(true)) {
        return Err(ApiError::bad_request("批量删除必须带 confirm:true 强确认"));
    }
    let raw_ids = match body.get("device_ids") {
        Some(Value::Array(items)) => items.clone(),
        Some(_) => return Err(ApiError::bad_request("请求体格式错误")),
        None => return Err(ApiError::bad_request("device_ids required")),
    };
    if raw_ids.is_empty() {
        return Err(ApiError::bad_request("device_ids required"));
    }
    if raw_ids.len() > 512 {
        return Err(ApiError::bad_request(format!(
            "单次批量删除不得超过 {BATCH_DELETE_MAX} 台"
        )));
    }
    let mut ids: Vec<i64> = Vec::new();
    for item in &raw_ids {
        let id = item
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or_else(|| ApiError::bad_request("请求体格式错误"))?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.len() > BATCH_DELETE_MAX {
        return Err(ApiError::bad_request(format!(
            "单次批量删除不得超过 {BATCH_DELETE_MAX} 台"
        )));
    }
    // 整批先校验绑定格式，避免后半段缺失标识时已有设备被删。
    let expected = body
        .get("expected_instances")
        .and_then(Value::as_object)
        .filter(|bindings| bindings.len() == ids.len())
        .ok_or_else(|| ApiError::bad_request("设备标识不完整，请刷新页面并重新选择"))?;
    let targets = ids
        .into_iter()
        .map(|id| {
            let instance =
                expected_instance(expected.get(&id.to_string()).and_then(Value::as_str))?;
            Ok((id, instance))
        })
        .collect::<ApiResult<Vec<_>>>()?;
    let mut results: Vec<Value> = Vec::with_capacity(targets.len());
    let mut deleted: i64 = 0;
    for (id, instance) in targets {
        match delete_one(&state, id, instance).await? {
            DeleteOutcome::Deleted(ip) => {
                deleted += 1;
                audit(
                    &state,
                    "device_batch_delete",
                    Some(id),
                    &addr.0,
                    &format!("ip={ip} ok"),
                );
                results.push(json!({ "id": id, "ip": ip, "ok": true }));
            }
            failed => {
                let error = if matches!(failed, DeleteOutcome::Missing) {
                    "设备不存在"
                } else {
                    DEVICE_REPLACED
                };
                audit(
                    &state,
                    "device_batch_delete",
                    Some(id),
                    &addr.0,
                    &format!("failed: {error}"),
                );
                results.push(json!({
                    "id": id, "ip": "", "ok": false, "error": error
                }));
            }
        }
    }
    // P1-8：顶层 ok 与 results 口径一致（全成功才 true）
    let all_ok = !results.is_empty()
        && results
            .iter()
            .all(|r| r.get("ok") == Some(&Value::Bool(true)));
    Ok(json_ok(json!({
        "ok": all_ok,
        "deleted": deleted,
        "results": results,
    })))
}

#[cfg(test)]
mod scan_job_tests {
    use super::*;

    #[test]
    fn configured_targets_obey_private_ipv4_boundaries() {
        assert_eq!(
            private_scan_cidr(" 192.168.31.9/24 ").unwrap(),
            "192.168.31.0/24"
        );
        assert_eq!(private_scan_cidr("10.0.0.8").unwrap(), "10.0.0.8/32");
        for invalid in ["", "127.0.0.1", "fd00::1", "8.8.8.8", "10.0.0.0/21"] {
            assert!(private_scan_cidr(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn old_jobs_keep_counts_when_migrated_or_breakdown_unavailable() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        ensure_scan_table(&conn).unwrap();
        conn.execute_batch(
            "ALTER TABLE scan_jobs DROP COLUMN failure_reasons_json;
             INSERT INTO scan_jobs(scan_id,status,total,probed,found,failed,save_failed)
             VALUES('old','error',3,3,1,2,1);",
        )
        .unwrap();
        ensure_scan_table(&conn).unwrap();
        ensure_scan_table(&conn).unwrap();
        let status = || {
            let job = conn
                .query_row(&format!("SELECT {JOB_COLS} FROM scan_jobs"), [], row_to_job)
                .unwrap();
            job_to_json(&job)
        };
        let migrated = status();
        assert_eq!(migrated["failed"], 2);
        assert_eq!(migrated["save_failed"], 1);
        assert_eq!(migrated["failure_reasons"]["other"], 2);
        let invalid = json!({
            "unreachable":0, "timeout":0, "unrecognized":0, "auth_failed":1, "other":0
        });
        conn.execute(
            "UPDATE scan_jobs SET failure_reasons_json=?1",
            [invalid.to_string()],
        )
        .unwrap();
        assert_eq!(status(), migrated);
    }

    #[test]
    fn startup_interrupts_old_scans_and_preserves_saved_results() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        recover_interrupted(&conn).unwrap();
        let table_exists: bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='scan_jobs')",[],|r|r.get(0)).unwrap();
        assert!(!table_exists);
        ensure_scan_table(&conn).unwrap();
        conn.execute(
            "INSERT INTO scan_jobs(scan_id,status,found,devices_json) VALUES('old','saving',2,?1),('running','running',0,'[]'),('done','done',0,'[]')",
            [json!([{"id":1,"ip":"192.0.2.1"}]).to_string()]
        ).unwrap();
        recover_interrupted(&conn).unwrap();
        let row=conn.query_row(
            &format!("SELECT {JOB_COLS} FROM scan_jobs WHERE scan_id='old'"),[],row_to_job
        ).unwrap();
        assert_eq!(row.status,"error");
        assert!(row.finished_at>0);
        assert_eq!(row.devices,json!([{"id":1,"ip":"192.0.2.1"}]));
        assert!(row.progress.contains("已保存 1 台"));
        assert_eq!(conn.query_row("SELECT count(*) FROM scan_jobs WHERE status='error'",[],|r|r.get::<_,i64>(0)).unwrap(),2);
        assert_eq!(conn.query_row("SELECT count(*) FROM scan_jobs WHERE status='done'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    }

    #[test]
    fn cancellation_only_wins_before_saving() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        ensure_scan_table(&conn).unwrap();
        conn.execute(
            "INSERT INTO scan_jobs(scan_id) VALUES ('early'),('late')",
            [],
        )
        .unwrap();
        assert!(request_scan_cancel(&conn, "early").unwrap().is_some());
        assert!(request_scan_cancel(&conn, "early").unwrap().is_none());
        assert_eq!(begin_saving(&conn, "early").unwrap(), Some(true));
        assert_eq!(begin_saving(&conn, "late").unwrap(), Some(false));
        assert!(request_scan_cancel(&conn, "late").unwrap().is_none());
        assert_eq!(begin_saving(&conn, "late").unwrap(), None);
    }

    #[test]
    fn expired_saving_job_loses_ownership_before_next_device_write() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        ensure_scan_table(&conn).unwrap();
        conn.execute(
            "INSERT INTO scan_jobs(scan_id,created_at) VALUES ('old', ?1), ('fresh', ?2)",
            params![now_ts() - (MAX_SCAN_DURATION_SECS as i64 + 121), now_ts()],
        ).unwrap();
        assert_eq!(begin_saving(&conn, "old").unwrap(), Some(false));
        assert_eq!(begin_saving(&conn, "fresh").unwrap(), Some(false));
        assert!(scan_is_saving(&conn, "old").unwrap());
        conn.execute("UPDATE scan_jobs SET found=2 WHERE scan_id='old'", []).unwrap();
        record_saved_device(&conn, "old", &json!({"id": 7})).unwrap();
        cleanup_scan_jobs(&conn);
        let (found, devices, progress): (i64, String, String) = conn.query_row(
            "SELECT found,devices_json,progress FROM scan_jobs WHERE scan_id='old'", [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).unwrap();
        assert_eq!(found, 2);
        assert_eq!(serde_json::from_str::<Value>(&devices).unwrap(), json!([{"id":7}]));
        assert!(progress.contains("已发现 2 台，已保存 1 台"));
        assert!(!scan_is_saving(&conn, "old").unwrap());
        assert!(scan_is_saving(&conn, "fresh").unwrap());
        assert!(!scan_is_saving(&conn, "missing").unwrap());
    }
}
