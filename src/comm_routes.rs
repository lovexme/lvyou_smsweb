//! 阶段2 B路：短信 / 拨号(TTS) / WiFi 批量 / SIM / OTA。
//!
//! 原版一致优先（路径/字段/设备端点对齐原版 HEAD 8fb613d
//! backend/routes/devices.py + backend/device_client.py），刻意偏离仅限
//! 修假成功与任务明确要求的安全收紧，逐项见下。AI 文档仅摘要引用
//! 文件名作新增参考（如《控制命令/短信命令/sendsms - 外发短信.md》），
//! 不复制原文；全部设备侧应答形态未真机验证。
//!
//! 设备端实际端点（原版代码事实）：
//! - 短信 GET /mgr?a=sendsms&sid=&phone=&content=（Digest，
//!   成功判定原版即严格：HTTP 200 且 JSON success===true）
//! - 拨号 GET /ctrl?token=&cmd=teldial&p1..p7（复用 ctrl 层：
//!   token 失效清缓存重抓重试一次、code 必须整数 0）
//! - WiFi GET /ap?a=apadd&ssid=&pwd=（Digest，原版只看 200）
//! - WiFi 当前值 POST /mgr?a=getHtmlData_index keys WIFI_NAME/WIFI_DBM
//! - SIM POST /mgr?a=updatePhnum form sim1Phnum/sim2Phnum（原版只看 200）
//! - OTA GET /ota?a=chkNewVer / updOtaOnline（Digest，
//!   字段 curVer/newVer/hasUpdate 为原版代码假设）
//!
//! 短信内容传输（风险标注）：原版 /mgr sendsms 与 AI 文档 ctrl sendsms
//! 均为 GET query 携带内容（ctrl 为 p3），无任何 POST 形态证据；
//! 发明 POST 形态可能真机不兼容，故保持原版 GET query 下发到设备
//! 局域网地址。风险：内容会出现在设备侧/中间环节的请求行日志中。
//! 缓解：内容百分号编码、服务端审计/错误/mock 录制一律不记内容与
//! 完整号码（只记长度与尾4）、不回显。真机确认 POST 可用后应切换。
//! 同理 WiFi pwd 走 /ap query（原版协议），审计/响应不回显密码。
//!
//! 刻意偏离原版（修假成功/安全）：
//! 1. 单台失败真实状态码 + {detail}（原版短信/拨号/SIM 失败也 200
//!    ok:false）；批量仍 200 + results 逐台如实，缺失 id 显式失败。
//! 2. WiFi/SIM/OTA 不再只看 HTTP 200：JSON success=false 或 code!=0
//!    判失败；WiFi 写后 askwfstore 回读含目标 ssid 才 ok；SIM 写后
//!    getHtmlData_index 回读号码一致才 ok 且才回写 DB（失败不回写）；
//!    OTA check 版本字段缺失判未知不报「已最新」，upgrade 后回读
//!    版本，超时/重启未确认返回 status=unknown|pending（ok:false
//!    但明确非失败定论，不假成功也不假失败）。
//! 3. WiFi 批量必须先 preview 拿 preview_id（10 分钟、单次使用），
//!    执行的 device_ids/ssid/pwd 必须与确认集一致，否则 400 拒绝
//!    且不下发（原版无绑定，预览后改集照样执行）。前端需把
//!    preview 返回的 preview_id 带回执行请求。
//! 4. OTA upgrade 必须 confirm:true（原版无确认门）。
//! 5. 短信 client_request_id 幂等去重（原版无幂等，超时重试可
//!    重复发送）；无 id 时同设备/卡槽/号码/内容 5 秒窗口内视为
//!    重复提交，返回首次结果不重复下发（合法同文重发需间隔
//!    >5s 或带不同 client_request_id）。
//! 6. 批量上限统一 64（原版 WiFi/SIM 为 128、OTA 为 64）；
//!    ssid/密码、SIM 号码、duration/TTS 等增加上限校验（原版多无）。
//! 7. 不做原版 istargetdevice 前置探测（短信/WiFi 原版先探测）：
//!    业务端点本身 Digest 认证，探测只增加请求数与副作用面；
//!    realm 已强制校验 asyncesp（与 config_routes 一致）。
//! 8. 限流经 platform::rate_check_and_add，DB 异常 fail-closed 500
//!    （原版部分 fail-open）；阈值对齐原版：短信 10/60s·设备、
//!    拨号 5/60s·设备、OTA 4/60s·客户端IP（check/upgrade 共用）。
//!
//! 全局鉴权/CSRF 由 lib.rs 中间件覆盖；响应不含 passwd/token/密码。
//!
//! v5.2.1 B 路（审查 P1-1/2/4/6 本文件部分）：
//! - SIM 批量强制 confirm:true（与 OTA upgrade 同契约），无 confirm
//!   整批 400 且设备零请求。SIM 单台报告未涉及，保持原契约（前端
//!   传 confirm 也兼容，多余字段忽略）。本文件其余批量写入口盘点：
//!   WiFi 批量=preview_id 确认集、OTA upgrade=confirm:true；
//!   OTA check / WiFi preview 为只读检查（仅回写固件版本缓存），
//!   不设 confirm 门。
//! - WiFi 批量在整批身份核对之外，逐台下发前（错峰等待之后）再
//!   复核 instance_id/dev_id/mac 并改用复核时读到的最新设备行；
//!   复核后被替换/删除的设备零写入、逐台报 identity_changed。
//!   残余 TOCTOU：复核与设备请求之间无与扫描/删除共用的
//!   per-device 锁（A 路机制尚不存在），窗口已收窄到单台请求
//!   发起前一瞬；A 路提供锁后应把复核+下发纳入同一临界区。
//! - 短信带请求号时以持久台账为最终去重依据。租约过期后只允许
//!   没有下发记录的占位恢复。已有台账仅回放，结果未知时需另行确认。
//!   新发送先持久化台账，失败不下发。下发后的更新异常标记 finalize_failed。

use crate::ctrl::{
    digest_authorization, parse_digest_challenge, pct_encode, read_body, CallStatus, CtrlError,
};
use crate::device_routes::wifi_store_ssids;
// v1.2 B 路：短信发送结果落 sms_sent（状态机见 inbox_routes 模块头）。
// 本文件内自带同构落库实现，不依赖 inbox_routes 先进 lib.rs；协调者
// 集成后可改为调用 inbox_routes::record_sent，schema/语义一致。
use crate::db::now_ts;
use crate::devices::{ctrl_error_detail, ctrl_error_to_api, redact_value, DeviceRecord};
use crate::error::{ApiError, ApiResult};
use crate::platform::{rate_check_and_add, record_audit};
use crate::AppState;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use sha2::Digest as _;
use std::collections::HashSet;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 批量上限（任务定版 64；原版 WiFi/SIM 128、OTA 64，见模块头偏离 6）。
pub const BATCH_MAX: usize = 64;
const BATCH_CONCURRENCY: usize = 4;
const BATCH_STAGGER_MS: u64 = 250;
/// OTA upgrade 并发更保守：升级含重启，错峰更长。
const OTA_UPGRADE_CONCURRENCY: usize = 2;
const OTA_UPGRADE_STAGGER_MS: u64 = 500;

const SMS_MAX_LEN: usize = 500; // 原版 BMSMSMAXLEN 默认
const TTS_MAX_LEN: usize = 500;
const DURATION_MAX: i64 = 3600;
const SMS_RATE_LIMIT: i64 = 10; // 原版 BMSMSRATELIMIT
const DIAL_RATE_LIMIT: i64 = 5; // 原版 BMDIALRATELIMIT
const OTA_RATE_LIMIT: i64 = 4; // 原版 BMOTARATELIMIT
const RATE_PERIOD_SECS: i64 = 60;
/// 无 client_request_id 时的防重复窗口（秒）。
const SMS_AUTO_DEDUP_WINDOW_SECS: i64 = 5;
/// v5.2.1（P1-4）：短信 pending 租约下限（秒）。实际租约取
/// max(本值, ctrl 单请求超时*4+30)，覆盖 Digest 401/stale 重发
/// 的最长在途时间（默认超时 8s 时租约 120s）；租约内 pending
/// 视为在途去重，过期转 unknown 后须先核对台账。
const SMS_PENDING_LEASE_MIN_SECS: i64 = 120;
/// WiFi preview 确认集有效期（秒）。
const WIFI_PREVIEW_TTL_SECS: i64 = 600;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/sms/send-direct", post(sms_send_direct))
        .route("/api/tel/dial", post(tel_dial))
        .route("/api/devices/batch/wifi/preview", post(wifi_preview))
        .route("/api/devices/batch/wifi", post(wifi_batch))
        .route("/api/devices/batch/sim", post(sim_batch))
        .route("/api/devices/batch/ota/check", post(ota_check))
        .route("/api/devices/batch/ota/upgrade", post(ota_upgrade))
        .route("/api/devices/batch/ota/resolve", post(ota_resolve))
        // 字面量 batch 路由在上，{id} 参数路由在后（原版同序防吞 batch）
        .route("/api/devices/{id}/sim", post(sim_one))
}

// ---------- 通用 helper（风格对齐 device_routes） ----------

fn json_ok(body: Value) -> Response {
    (StatusCode::OK, Json(body)).into_response()
}

pub struct ClientIp(pub String);

impl<S> FromRequestParts<S> for ClientIp
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let ip = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(a)| a.ip().to_string())
            .unwrap_or_default();
        Ok(ClientIp(ip))
    }
}

/// 审计（detail 调用方已脱敏：不记短信/TTS 内容、WiFi 密码、token；
/// 号码只记尾4）。
fn audit(state: &AppState, action: &str, device_id: Option<i64>, ip: &str, detail: &str) {
    record_audit(state, action, device_id, ip, detail);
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

fn parse_device_id(body: &Value) -> ApiResult<i64> {
    match body.get("deviceId").or_else(|| body.get("device_id")) {
        Some(Value::Number(n)) => n
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or_else(|| ApiError::bad_request("请求体格式错误")),
        Some(_) => Err(ApiError::bad_request("请求体格式错误")),
        None => Err(ApiError::bad_request("deviceId required")),
    }
}

fn parse_slot(body: &Value) -> ApiResult<i64> {
    match body.get("slot") {
        Some(Value::Number(n)) => match n.as_i64() {
            Some(s @ (1 | 2)) => Ok(s),
            _ => Err(ApiError::bad_request("slot must be 1 or 2")),
        },
        Some(Value::String(s)) => match s.trim() {
            "1" => Ok(1),
            "2" => Ok(2),
            _ => Err(ApiError::bad_request("slot must be 1 or 2")),
        },
        Some(_) => Err(ApiError::bad_request("请求体格式错误")),
        None => Err(ApiError::bad_request("slot must be 1 or 2")),
    }
}

/// 原版 PHONE_RE ^\+?[0-9]{5,15}$（strip 后）。
fn validate_phone(raw: &str) -> ApiResult<String> {
    let phone = raw.trim();
    let digits = phone.strip_prefix('+').unwrap_or(phone);
    if (5..=15).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) {
        Ok(phone.to_string())
    } else {
        Err(ApiError::bad_request("手机号格式不正确"))
    }
}

fn phone_field(body: &Value) -> ApiResult<String> {
    match body.get("phone") {
        Some(Value::String(s)) => validate_phone(s),
        _ => Err(ApiError::bad_request("手机号格式不正确")),
    }
}

fn mask_phone(phone: &str) -> String {
    let tail: String = phone
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("****{tail}")
}

fn get_device_or_404(state: &AppState, id: i64, detail: &str) -> ApiResult<DeviceRecord> {
    state
        .db
        .get_device(id)
        .map_err(|_| ApiError::internal("服务器内部错误"))?
        .ok_or_else(|| ApiError::not_found(detail.to_string()))
}

/// 批量 device_ids 解析：去重保序、非空、上限 64。
fn parse_batch_ids(body: &Value) -> ApiResult<Vec<i64>> {
    let raw = body
        .get("device_ids")
        .or_else(|| body.get("deviceIds"))
        .ok_or_else(|| ApiError::bad_request("device_ids required"))?;
    let items = raw
        .as_array()
        .ok_or_else(|| ApiError::bad_request("请求体格式错误"))?;
    let mut out: Vec<i64> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    for item in items {
        let id = item
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or_else(|| ApiError::bad_request("请求体格式错误"))?;
        if seen.insert(id) {
            out.push(id);
        }
    }
    if out.is_empty() {
        return Err(ApiError::bad_request("device_ids required"));
    }
    if out.len() > BATCH_MAX {
        return Err(ApiError::bad_request(format!(
            "单次批量操作不得超过 {BATCH_MAX} 台"
        )));
    }
    Ok(out)
}

/// 限流：超限 429，DB 异常 fail-closed 500（不放行）。
fn rate_gate(
    state: &AppState,
    scope: &str,
    key: &str,
    limit: i64,
    too_many_detail: &str,
) -> ApiResult<()> {
    match rate_check_and_add(state, scope, key, limit, RATE_PERIOD_SECS) {
        Ok(true) => Ok(()),
        Ok(false) => Err(ApiError::too_many_requests(too_many_detail.to_string())),
        Err(_) => Err(ApiError::internal("限流服务异常，请稍后重试")),
    }
}

/// v5.2.1（P1-1）：批量写确认门，字段契约 confirm:true（与 D 路
/// 前端约定、与 device_routes::require_confirm 同文案）。
fn require_confirm(body: &Value) -> ApiResult<()> {
    if body.get("confirm") == Some(&Value::Bool(true)) {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "该操作需要确认后才能执行（confirm:true）",
        ))
    }
}

fn sha256_hex(data: &str) -> String {
    sha2::Sha256::digest(data.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// ---------- 模块内幂等建表（不改 db.rs） ----------

fn ensure_tables(state: &AppState) -> Result<(), String> {
    let conn = state.db.lock_conn();
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS comm_sms_requests (
             request_key TEXT PRIMARY KEY,
             fingerprint TEXT NOT NULL,
             dedupe_fingerprint TEXT NOT NULL DEFAULT '',
             sender_scope TEXT NOT NULL DEFAULT '',
             claim_generation TEXT NOT NULL DEFAULT '',
             device_id INTEGER NOT NULL,
             status TEXT NOT NULL DEFAULT 'pending',
             http_status INTEGER NOT NULL DEFAULT 0,
             response_json TEXT NOT NULL DEFAULT '',
             created_ts INTEGER NOT NULL,
             updated_ts INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS comm_wifi_previews (
             preview_id TEXT PRIMARY KEY,
             device_ids_json TEXT NOT NULL,
             ssid TEXT NOT NULL,
             pwd_hash TEXT NOT NULL,
             used INTEGER NOT NULL DEFAULT 0,
             created_ts INTEGER NOT NULL,
             expires_ts INTEGER NOT NULL,
             identities_json TEXT NOT NULL DEFAULT ''
         );
         CREATE TABLE IF NOT EXISTS comm_ota_pending (
             instance_id TEXT PRIMARY KEY,
             device_id INTEGER NOT NULL,
             candidate TEXT NOT NULL,
             created_ts INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_comm_sms_fingerprint
             ON comm_sms_requests(fingerprint, status);",
    )
    .map_err(|e| e.to_string())?;
    // Separate request-id binding from cross-client duplicate detection.
    // Historical rows have no separate scope: do not infer old sender numbers.
    for column in ["dedupe_fingerprint", "sender_scope", "claim_generation"] {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('comm_sms_requests') WHERE name=?1)",
            [column], |r| r.get(0),
        ).map_err(|e| e.to_string())?;
        if !exists {
            conn.execute(&format!("ALTER TABLE comm_sms_requests ADD COLUMN {column} TEXT NOT NULL DEFAULT ''"), [])
                .map_err(|e| e.to_string())?;
        }
    }
    conn.execute_batch("CREATE INDEX IF NOT EXISTS idx_comm_sms_dedupe ON comm_sms_requests(dedupe_fingerprint,status)")
        .map_err(|e| e.to_string())?;
    // v5.1.1（01）：存量 comm_wifi_previews 补 identities_json 列（幂等）。
    // 旧预览该列为空，执行时按身份缺失整批拒绝、要求重新预览（fail-closed）。
    let has_col: bool = {
        let mut stmt = conn
            .prepare("PRAGMA table_info(comm_wifi_previews)")
            .map_err(|e| e.to_string())?;
        let cols = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .map_err(|e| e.to_string())?;
        let mut found = false;
        for c in cols {
            if c.map_err(|e| e.to_string())? == "identities_json" {
                found = true;
            }
        }
        found
    };
    if !has_col {
        match conn.execute(
            "ALTER TABLE comm_wifi_previews ADD COLUMN identities_json TEXT NOT NULL DEFAULT ''",
            [],
        ) {
            Ok(_) => {}
            Err(e) if e.to_string().contains("duplicate column") => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    // Persist the bound request fingerprint with the ledger, beyond cache retention.
    let has_binding = {
        let mut stmt = conn.prepare("PRAGMA table_info(sms_sent)").map_err(|e|e.to_string())?;
        let cols = stmt.query_map([], |r|r.get::<_,String>(1)).map_err(|e|e.to_string())?;
        let mut found = false;
        for col in cols {
            if col.map_err(|e|e.to_string())? == "request_fingerprint" { found = true; }
        }
        found
    };
    if !has_binding {
        conn.execute("ALTER TABLE sms_sent ADD COLUMN request_fingerprint TEXT NOT NULL DEFAULT ''", [])
            .map_err(|e|e.to_string())?;
    }
    let has_scope: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sms_sent') WHERE name='sender_scope')",
        [], |r|r.get(0),
    ).map_err(|e|e.to_string())?;
    if !has_scope {
        conn.execute("ALTER TABLE sms_sent ADD COLUMN sender_scope TEXT NOT NULL DEFAULT ''", [])
            .map_err(|e|e.to_string())?;
    }
    Ok(())
}

fn db_exec(state: &AppState, sql: &str, params: &[&dyn rusqlite::ToSql]) -> Result<usize, String> {
    let conn = state.db.lock_conn();
    conn.execute(sql, params).map_err(|e| e.to_string())
}

// ---------- v5.1.1（01）WiFi 预览设备身份绑定 ----------

/// 预览时保存的单台身份：instance_id（A 路 db 层不可复用实例标识，
/// 本路直接读 devices.instance_id 列，列不存在/为空时为空串，不依赖
/// DeviceRecord 字段，A 路落地前后均可编译运行）+ 硬件标识 dev_id/mac。
/// missing=true 表示预览时该 id 不存在；执行时若出现同 id 设备视为身份变化。
#[derive(Clone, Debug, PartialEq)]
struct DeviceIdentity {
    id: i64,
    instance_id: String,
    dev_id: String,
    mac: String,
    missing: bool,
}

fn read_instance_id(state: &AppState, id: i64) -> String {
    let conn = state.db.lock_conn();
    // 列不存在（A 路未落地）时 query 报错 -> 空串，仅靠硬件标识核对。
    conn.query_row(
        "SELECT COALESCE(instance_id,'') FROM devices WHERE id=?1",
        rusqlite::params![id],
        |r| r.get::<_, String>(0),
    )
    .unwrap_or_default()
    .trim()
    .to_string()
}

fn capture_identity(state: &AppState, dev: &DeviceRecord) -> DeviceIdentity {
    DeviceIdentity {
        id: dev.id,
        // 优先用同一行读到的 instance_id（与 dev_id/mac 同快照），
        // 字段为空时才单独查列（兼容旧 DeviceRecord 构造）。
        instance_id: if dev.instance_id.trim().is_empty() {
            read_instance_id(state, dev.id)
        } else {
            dev.instance_id.trim().to_string()
        },
        dev_id: dev.dev_id.trim().to_string(),
        mac: dev.mac.trim().to_ascii_lowercase(),
        missing: false,
    }
}

fn identity_to_json(i: &DeviceIdentity) -> Value {
    json!({
        "id": i.id, "instance_id": i.instance_id,
        "dev_id": i.dev_id, "mac": i.mac, "missing": i.missing
    })
}

fn identity_from_json(v: &Value) -> Option<DeviceIdentity> {
    Some(DeviceIdentity {
        id: v.get("id")?.as_i64()?,
        instance_id: v
            .get("instance_id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string(),
        dev_id: v
            .get("dev_id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string(),
        mac: v
            .get("mac")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase(),
        missing: v.get("missing").and_then(|x| x.as_bool()).unwrap_or(false),
    })
}

/// 执行前整批身份核对：任一台消失（预览时存在）、新出现（预览时缺失）、
/// instance_id/dev_id/mac 任一不一致 -> Err(该 id)，调用方整批拒绝、零写入。
/// 字段精确相等才通过（空串对非空也算变化，fail-closed 要求重新预览）；
/// 残余风险：instance_id 未落地且 dev_id/mac 均为空的设备只能按 id 核对。
fn verify_identities(state: &AppState, stored: &[DeviceIdentity]) -> Result<(), i64> {
    for want in stored {
        match state.db.get_device(want.id) {
            Ok(Some(dev)) => {
                if want.missing {
                    return Err(want.id);
                }
                if capture_identity(state, &dev) != *want {
                    return Err(want.id);
                }
            }
            Ok(None) => {
                if !want.missing {
                    return Err(want.id);
                }
            }
            Err(_) => return Err(want.id),
        }
    }
    Ok(())
}

// ---------- 设备 Digest 直连（ctrl 层 digest_request 为私有，此处复用
// pub 的 challenge 解析/授权计算实现同一流程：无认证→401→带认证重发
// 一次，stale 再多一次；不 preemptive、不跟随重定向） ----------

fn http_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        // 禁止降级为 reqwest::Client::new()（会重新启用重定向并继承环境代理，破坏 SSRF/凭据边界）；
        // 构造失败时直接 fail-fast 报错，与 ctrl::CtrlClient::new 保持一致。
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(3))
            .build()
            .expect("构造 HTTP 客户端失败")
    })
}

async fn digest_req(
    state: &AppState,
    dev: &DeviceRecord,
    method: &str,
    uri: &str,
    body: Option<Vec<u8>>,
    timeout: Duration,
) -> Result<(u16, String), CtrlError> {
    let target = dev.to_target();
    let base = state.ctrl.validate_base(&target.base_url)?;
    let url = format!("{base}{uri}");
    let mut auth: Option<String> = None;
    let mut stale_retried = false;
    loop {
        let mut req = match method {
            "POST" => http_client().post(&url),
            _ => http_client().get(&url),
        }
        .timeout(timeout);
        if let Some(b) = &body {
            req = req
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .body(b.clone());
        }
        if let Some(a) = &auth {
            req = req.header(reqwest::header::AUTHORIZATION, a);
        }
        let resp = req.send().await.map_err(|e| {
            if e.is_timeout() {
                CtrlError::Timeout
            } else if e.is_connect() {
                CtrlError::Connect("连接设备失败".into())
            } else {
                CtrlError::UnknownOutcome("设备请求结果未知".into())
            }
        })?;
        let status = resp.status().as_u16();
        if status != 401 {
            let text = read_body(resp).await?;
            return Ok((status, text));
        }
        let headers: Vec<String> = resp
            .headers()
            .get_all(reqwest::header::WWW_AUTHENTICATE)
            .iter()
            .filter_map(|v| v.to_str().ok().map(|s| s.to_string()))
            .collect();
        // 401 应答体同样走流式有界读取，丢弃内容但受 2MiB 上限保护，防恶意大包 OOM
        let _ = read_body(resp).await;
        let challenge = headers
            .iter()
            .find_map(|h| parse_digest_challenge(h))
            .ok_or_else(|| CtrlError::AuthFailed("401 无 Digest challenge".into()))?;
        if challenge.realm != "asyncesp" {
            return Err(CtrlError::AuthFailed("设备 realm 不匹配".into()));
        }
        if auth.is_some() {
            if challenge.stale && !stale_retried {
                stale_retried = true;
            } else {
                return Err(CtrlError::AuthFailed(
                    "Digest 认证被拒绝（账号/密码可能错误）".into(),
                ));
            }
        }
        auth = Some(digest_authorization(
            &challenge,
            method,
            uri,
            &target.user,
            &target.password,
            body.as_deref(),
        )?);
    }
}

fn ctrl_timeout(state: &AppState) -> Duration {
    state.ctrl.timeout
}

fn parse_json_body(text: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text.trim()).ok()
}

/// JSON 应答业务判定收紧：success=false 或整数 code!=0 即业务失败。
fn business_failure(v: &Value) -> Option<CtrlError> {
    if v.get("success") == Some(&Value::Bool(false)) {
        let note = v
            .get("note")
            .or_else(|| v.get("error"))
            .and_then(|n| n.as_str())
            .unwrap_or("")
            .chars()
            .take(120)
            .collect::<String>();
        return Some(CtrlError::BusinessFailed {
            code: None,
            detail: note,
        });
    }
    if let Some(code) = v.get("code").and_then(|c| c.as_i64()) {
        if code != 0 {
            let note = v
                .get("note")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .chars()
                .take(120)
                .collect::<String>();
            return Some(CtrlError::BusinessFailed {
                code: Some(code),
                detail: note,
            });
        }
    }
    None
}

/// 写类 Digest 端点通用判定：非 200 -> Http；200 + 业务失败 -> Business。
fn check_write_response(status: u16, text: &str) -> Result<(), CtrlError> {
    if status != 200 {
        return Err(CtrlError::Http {
            status,
            detail: String::new(),
        });
    }
    if let Some(v) = parse_json_body(text) {
        if let Some(e) = business_failure(&v) {
            return Err(e);
        }
    }
    Ok(())
}

/// POST /mgr?a=getHtmlData_index（E1 手拼未编码 keys body，逐字复刻
/// 原版 json.dumps 分隔符形态）取 data 对象。
async fn get_html_data_index(
    state: &AppState,
    dev: &DeviceRecord,
    keys: &[&str],
) -> Result<Value, CtrlError> {
    let keys_json = keys
        .iter()
        .copied()
        .chain((!keys.contains(&"DEV_ID")).then_some("DEV_ID"))
        .map(|k| format!("\"{k}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let body = format!("keys={{\"keys\": [{keys_json}]}}").into_bytes();
    let (status, text) = digest_req(
        state,
        dev,
        "POST",
        "/mgr?a=getHtmlData_index",
        Some(body),
        ctrl_timeout(state),
    )
    .await?;
    if status != 200 {
        return Err(CtrlError::Http {
            status,
            detail: String::new(),
        });
    }
    let v = parse_json_body(&text)
        .ok_or_else(|| CtrlError::Malformed("getHtmlData_index 应答非 JSON".into()))?;
    if let Some(e) = business_failure(&v) {
        return Err(e);
    }
    // 原版判定：success 真值 + data 为 dict
    let success_ok = matches!(v.get("success"), Some(Value::Bool(true)))
        || v.get("success").and_then(|s| s.as_i64()) == Some(1);
    let data = v.get("data").cloned().unwrap_or(Value::Null);
    if !success_ok || !data.is_object() {
        return Err(CtrlError::Malformed(
            "getHtmlData_index 应答缺 success/data".into(),
        ));
    }
    crate::devices::verify_reported_identity(state,dev,&[&v,&data])
        .map_err(|e|CtrlError::Blocked(e.detail))?;
    Ok(data)
}

/// v5.1.1（SIM 清空）：字段存在且为字符串/数字才 Some（明确空串 = Some("")，
/// 算清空）；字段缺失/为 null/类型不明 = None，不得当作空串验证通过。
fn data_string_opt(data: &Value, key: &str) -> Option<String> {
    match data.get(key) {
        Some(Value::String(s)) => Some(s.trim().to_string()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

fn data_string(data: &Value, key: &str) -> String {
    match data.get(key) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// 版本号归一化：去空白与前导 v/V（设备 chkNewVer 的 newVer 是 "166"，
/// 而 getHtmlData_index 的 DEV_VER 拆出的固件是 "v166"，同版本必须判等）。
fn ver_key(v: &str) -> String {
    v.trim().trim_start_matches(['v', 'V']).to_string()
}

// ---------- 批量执行骨架（分批并发 + 错峰 + 保序 + 缺失显式失败） ----------

enum Slot {
    Missing(i64),
    Device(DeviceRecord),
}

fn resolve_slots(state: &AppState, ids: &[i64]) -> ApiResult<Vec<Slot>> {
    ids.iter()
        .map(|id| match state.db.get_device(*id) {
            Ok(Some(dev)) => Ok(Slot::Device(dev)),
            Ok(None) => Ok(Slot::Missing(*id)),
            Err(_) => Err(ApiError::internal("服务器内部错误")),
        })
        .collect()
}

async fn run_batch<F, Fut>(
    slots: Vec<Slot>,
    concurrency: usize,
    stagger_ms: u64,
    missing_result: fn(i64) -> Value,
    task: F,
) -> Vec<Value>
where
    F: Fn(DeviceRecord) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Value> + Send + 'static,
{
    let mut results: Vec<Option<Value>> = slots
        .iter()
        .map(|s| match s {
            Slot::Missing(id) => Some(missing_result(*id)),
            Slot::Device(_) => None,
        })
        .collect();
    let device_indexes: Vec<usize> = slots
        .iter()
        .enumerate()
        .filter_map(|(i, s)| match s {
            Slot::Device(_) => Some(i),
            Slot::Missing(_) => None,
        })
        .collect();
    for chunk in device_indexes.chunks(concurrency.max(1)) {
        let mut handles = Vec::with_capacity(chunk.len());
        for (pos, &idx) in chunk.iter().enumerate() {
            let Slot::Device(dev) = &slots[idx] else {
                unreachable!()
            };
            let dev = dev.clone();
            let task = task.clone();
            handles.push(tokio::spawn(async move {
                if pos > 0 && stagger_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(stagger_ms * pos as u64)).await;
                }
                (idx, task(dev).await)
            }));
        }
        for handle in handles {
            match handle.await {
                Ok((idx, value)) => results[idx] = Some(value),
                Err(e) => eprintln!("批量任务异常: {e}"),
            }
        }
    }
    results
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            r.unwrap_or_else(|| {
                let id = match &slots[i] {
                    Slot::Missing(id) => *id,
                    Slot::Device(dev) => dev.id,
                };
                json!({"id": id, "ip": "", "ok": false, "error": "批量任务异常，结果未确认"})
            })
        })
        .collect()
}

fn batch_response(results: Vec<Value>) -> Response {
    let success = results.iter().filter(|r| r["ok"] == json!(true)).count();
    let total = results.len();
    json_ok(json!({
        "ok": success == total,
        "results": results,
        "success_count": success,
        "failure_count": total - success,
    }))
}

// ---------- 1. 短信 POST /api/sms/send-direct ----------

struct SmsClaim {
    key: String,
    fingerprint: String,
    raw_fingerprint: String,
    legacy_fingerprint: String,
    sender_scope: String,
    legacy_candidates: String,
    bound: bool,
    expected_instance: Option<String>,
    actual_instance: String,
    slot: i64,
    phone: String,
    content: String,
    confirm_resend: bool,
    generation: String,
    auto: bool,
}

enum ClaimOutcome {
    /// 占位成功；recovered_from_unknown=true 表示本次是过期
    /// pending 转 unknown 后的恢复重发（原请求结果未知）。
    Claimed {
        recovered_from_unknown: bool,
    },
    Replay(u16, Value),
    InFlight,
    RecentDuplicate,
    UnresolvedEarlier,
    Conflict,
}

/// pending 租约（秒）：见 SMS_PENDING_LEASE_MIN_SECS。
pub(crate) fn sms_pending_lease_secs(state: &AppState) -> i64 {
    let timeout_secs = state.ctrl.timeout.as_secs() as i64;
    SMS_PENDING_LEASE_MIN_SECS.max(timeout_secs.saturating_mul(4) + 30)
}

fn ledger_status(status: &str, created: Option<i64>, cutoff: i64) -> &str {
    match status {
        "dispatched" if created.is_some_and(|t| t >= cutoff) => "pending",
        "dispatched" => "unknown",
        other => other,
    }
}

// Historical rows saved the request's original registration instance but
// not its sender number. A matching payload is replay-only: never infer
// that a later SIM is the original sender, and never dispatch it again.
fn replay_binding(claim: &SmsClaim, recorded: &str, instance: &str) -> Option<bool> {
    if !claim.bound && (recorded == claim.fingerprint || recorded.is_empty()) {
        return Some(false);
    }
    if claim.bound && claim.expected_instance.as_deref().is_some_and(|id| id != instance) {
        return None;
    }
    if recorded == claim.fingerprint || recorded == claim.raw_fingerprint {
        return Some(false);
    }
    if claim.bound && (recorded.is_empty() || recorded == claim.legacy_fingerprint)
        && !instance.is_empty() {
        return Some(true);
    }
    None
}

fn sms_sender_scope(dev: &DeviceRecord, slot: i64) -> String {
    if dev.instance_id.is_empty() { return String::new(); }
    let number = if slot == 1 { &dev.sim1number } else { &dev.sim2number };
    sha256_hex(&json!([dev.instance_id, slot, number.trim()]).to_string())
}

fn sms_claim(state: &AppState, claim: &SmsClaim, device_id: i64) -> Result<ClaimOutcome, String> {
    // v5.1.1（02）：整段占位在同一 DB 锁内完成，查-判-插原子化，
    // 并发同内容不同请求号也只有一个能占位下发。
    // 判定顺序：先把过期 pending 转 unknown（v5.2.1 P1-4 租约），
    // 再查处理中/已处理记录，最后判 5s 去重窗口。租约内 pending
    // 不被窗口过期逻辑删除重发（丢响应重试不重复下发）；过期
    // pending 转 unknown 后同号仅允许无台账的占位恢复。
    // 无请求号路径同样先查同指纹的处理中/已处理记录（含带请求号的记录）。
    let now = now_ts();
    let lease = sms_pending_lease_secs(state);
    let conn = state.db.lock_conn();
    // 租约过期 pending -> unknown（保留行作恢复依据与审计痕迹；
    // 响应体写明 unknown 语义，恢复重发时以新结果覆盖同 key 行）。
    let swept = conn
        .execute(
            "UPDATE comm_sms_requests SET status='unknown', http_status=409, \
             response_json=?2, updated_ts=?3 \
             WHERE status='pending' AND created_ts < ?1",
            rusqlite::params![
                now - lease,
                json!({
                    "ok": false, "status": "unknown", "recoverable": true,
                    "detail": "原发送请求超时未确认（pending 租约过期），结果未知；请先核实发送记录，避免重复发送"
                })
                .to_string(),
                now
            ],
        )
        .map_err(|e| format!("短信 pending 租约回收失败: {e}"))?;
    if swept > 0 {
        eprintln!("短信 pending 租约过期转 unknown: {swept} 条（租约 {lease}s）");
        // sms_sent 台账同步：长期 dispatched（崩溃遗留）转 unknown，
        // 后续 502/503 仍可推进；表不存在（尚未发过）时跳过。
        let has_sent: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='sms_sent'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n > 0)
            .unwrap_or(false);
        if has_sent {
            if let Err(e) = conn.execute(
                "UPDATE sms_sent SET status='unknown', \
                 detail='发送进程中断或结果未确认（pending 租约过期），请核实后再决定是否重新发送', updated_ts=?2 \
                 WHERE status='dispatched' AND created_ts < ?1",
                rusqlite::params![now - lease, now],
            ) {
                eprintln!("sms_sent dispatched 转 unknown 失败（发送继续）: {e}");
            }
        }
    }
    // 清理只删超期 done / 超期 unknown（按转 unknown 时间计）；
    // pending 永不被清理直接删除，必须先经租约转 unknown。
    let _ = conn.execute(
        "DELETE FROM comm_sms_requests WHERE \
         (status='done' AND created_ts < ?1) OR (status='unknown' AND updated_ts < ?1)",
        rusqlite::params![now - 7 * 24 * 3600],
    );
    type Row = (String, String, String, i64, String, i64);
    let fetch = |sql: &str, key: &str| -> Result<Option<Row>, String> {
        match conn.query_row(sql, rusqlite::params![key], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
            ))
        }) {
            Ok(row) => Ok(Some(row)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    };
    const COLS: &str = "request_key,fingerprint,status,http_status,response_json,created_ts";
    let replay = |http_status: i64, response_json: &str| -> ClaimOutcome {
        let mut body: Value = serde_json::from_str(response_json).unwrap_or_else(|_| json!({}));
        if let Some(obj) = body.as_object_mut() {
            obj.insert("deduplicated".into(), json!(true));
        }
        ClaimOutcome::Replay(u16::try_from(http_status).unwrap_or(500), body)
    };

    let mut recovered_from_unknown = false;
    let mut historical_binding = false;
    if let Some((_, fingerprint, status, http_status, response_json, created_ts)) = fetch(
        &format!("SELECT {COLS} FROM comm_sms_requests WHERE request_key=?1"),
        &claim.key,
    )? {
        let exact = fingerprint == claim.fingerprint || fingerprint == claim.raw_fingerprint;
        if !exact {
            if claim.bound && fingerprint == claim.legacy_fingerprint {
                historical_binding = true;
            } else {
                return Ok(ClaimOutcome::Conflict);
            }
        }
        if status == "pending" {
            // 租约内在途：去重拒绝，不重复下发
            return Ok(ClaimOutcome::InFlight);
        }
        if status == "unknown" && !historical_binding {
            // 删除过期占位，继续核对持久台账，仅无记录时重新占位（仍在锁内，
            // 并发恢复只有一个能占位）；新下发与原请求的关系在
            // 响应 recovered_from_unknown 中明示。
            conn.execute(
                "DELETE FROM comm_sms_requests WHERE request_key=?1 AND status='unknown'",
                rusqlite::params![claim.key],
            )
            .map_err(|e| e.to_string())?;
            recovered_from_unknown = true;
        }
        // 已处理（done）：带请求号恒回放首次结果；无请求号仅 5s
        // 窗口内回放，窗口外视为合法同文重发，删旧占位后重新
        // 占位（仍在锁内，无竞态）。unknown 不进回放，走恢复占位。
        if status == "done" && !historical_binding {
            if !claim.auto || now - created_ts < SMS_AUTO_DEDUP_WINDOW_SECS {
                return Ok(replay(http_status, &response_json));
            }
            let _ = conn.execute(
                "DELETE FROM comm_sms_requests WHERE request_key=?1 AND status='done' AND created_ts=?2",
                rusqlite::params![claim.key, created_ts],
            );
        }
    }

    // 请求缓存只保留七天。台账可能更久，也可能在 finalize 前已收到
    // 送达回执。同号在台账存在期间只作回放，哪怕旧占位已清理。
    // 仍在 claim 的 DB 锁内；查询失败不能当作「没有历史记录」。
    if let Some(key) = claim.key.strip_prefix("cid:") {
        let row = conn.query_row(
            "SELECT device_id,slot,phone,content,status,created_ts,request_fingerprint,COALESCE(instance_id,'') FROM sms_sent WHERE request_key=?1",
            [key],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                ))
            },
        );
        match row {
            Ok((id, slot, phone, content, status, created, binding, instance)) => {
                if sha256_hex(&format!("{id}|{slot}|{phone}|{content}")) != claim.legacy_fingerprint {
                    return Ok(ClaimOutcome::Conflict);
                }
                let Some(unverified) = replay_binding(claim, &binding, &instance) else {
                    return Ok(ClaimOutcome::Conflict);
                };
                let status = ledger_status(&status, created, now.saturating_sub(lease));
                return Ok(ClaimOutcome::Replay(
                    200,
                    json!({
                        "ok":matches!(status,"accepted"|"sent"|"delivered"),
                        "deviceId":id,"slot":slot,"status":status,"request_key":key,
                        "deduplicated":true,"recovered_from_unknown":false,"finalize_failed":false,
                        "sender_binding_unverified": unverified
                    }),
                ));
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => {}
            Err(e) => return Err(e.to_string()),
        }
    }

    if historical_binding { return Ok(ClaimOutcome::Conflict); }

    // All new request shapes use identical content+current registration/SIM
    // scope. For historical rows accept only familiar hash variants, or a
    // matching original ledger payload/instance where that proof is present.
    const SAME_SENDER: &str = "(       (dedupe_fingerprint=?1 AND (sender_scope=?3 OR sender_scope='')) OR        (dedupe_fingerprint='' AND fingerprint IN (SELECT value FROM json_each(?4)))    )";
    // 同指纹其他记录：处理中 -> 拒绝并发重复下发（覆盖重试换新请求号、
    // 以及无请求号重试撞上带请求号的在途发送）。
    let pending_other: Option<String> = match conn.query_row(
        &format!("SELECT request_key FROM comm_sms_requests WHERE {SAME_SENDER} AND status='pending' AND request_key<>?2 LIMIT 1"),
        rusqlite::params![claim.legacy_fingerprint, claim.key, claim.sender_scope, claim.legacy_candidates],
        |r| r.get::<_, String>(0),
    ) {
        Ok(k) => Some(k),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => return Err(e.to_string()),
    };
    if pending_other.is_some() {
        return Ok(ClaimOutcome::InFlight);
    }
    // A different request key (or the old automatic 5s cache expiring)
    // is not proof that a dispatched SMS can be sent again. Read the
    // persistent ledger, including historical rows without sender_scope.
    let previous: Option<(String,Option<i64>)> = conn.query_row(
        "SELECT status,created_ts FROM sms_sent WHERE device_id=?1 AND slot=?2 AND phone=?3 AND content=?4
         AND (sender_scope=?5 OR (sender_scope='' AND (COALESCE(instance_id,'')=?6 OR COALESCE(instance_id,'')='')))
         AND status IN ('dispatched','unknown')
         ORDER BY CASE WHEN status='dispatched' AND created_ts>=?7 THEN 0 ELSE 1 END,id DESC LIMIT 1",
        rusqlite::params![device_id,claim.slot,claim.phone,claim.content,claim.sender_scope,claim.actual_instance,now.saturating_sub(lease)],
        |r|Ok((r.get(0)?,r.get(1)?)),
    ).optional().map_err(|e|e.to_string())?;
    if let Some((status,created))=previous {
        if ledger_status(&status,created,now.saturating_sub(lease))=="pending" {
            return Ok(ClaimOutcome::InFlight);
        }
        if !claim.confirm_resend { return Ok(ClaimOutcome::UnresolvedEarlier); }
    }
    let uncertain_cache: bool=conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM comm_sms_requests WHERE {SAME_SENDER} AND status='unknown' AND request_key<>?2)"),
        rusqlite::params![claim.legacy_fingerprint,claim.key,claim.sender_scope,claim.legacy_candidates],
        |r|r.get(0),
    ).map_err(|e|e.to_string())?;
    // A lost finalization can leave an uncertain cache while a later receipt
    // settles the original ledger. Do not silently treat a *new* request as
    // proof of intentional resend. Query the old request or explicitly
    // confirm a fresh ID; normal completed cache behavior below is unchanged.
    if (uncertain_cache || recovered_from_unknown) && !claim.confirm_resend {
        let prior_dispatch: bool=conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sms_sent WHERE device_id=?1 AND slot=?2 AND phone=?3 AND content=?4
             AND (sender_scope=?5 OR (sender_scope='' AND (COALESCE(instance_id,'')=?6 OR COALESCE(instance_id,'')=''))))",
            rusqlite::params![device_id,claim.slot,claim.phone,claim.content,claim.sender_scope,claim.actual_instance],
            |r|r.get(0),
        ).map_err(|e|e.to_string())?;
        if prior_dispatch { return Ok(ClaimOutcome::UnresolvedEarlier); }
    }
    // 同指纹其他 unknown（原请求换号恢复场景）：本次占位即恢复
    // 重发，清除 unknown 痕迹行并标记（审计/响应留痕，不再僵死）。
    let unknown_other = conn
        .execute(
            &format!("DELETE FROM comm_sms_requests WHERE {SAME_SENDER} AND status='unknown' AND request_key<>?2"),
            rusqlite::params![claim.legacy_fingerprint, claim.key, claim.sender_scope, claim.legacy_candidates],
        )
        .map_err(|e| e.to_string())?;
    if unknown_other > 0 {
        recovered_from_unknown = true;
    }
    // 无请求号：同指纹已处理记录在 5s 窗口内回放（先查已处理，再判窗口）。
    {
        let done_other: Option<(i64, String, i64)> = match conn.query_row(
            &format!("SELECT http_status,response_json,created_ts FROM comm_sms_requests WHERE {SAME_SENDER} AND status='done' AND request_key<>?2 AND (?5 OR (NOT ?6 AND request_key LIKE 'auto:%')) ORDER BY created_ts DESC LIMIT 1"),
            rusqlite::params![claim.legacy_fingerprint, claim.key, claim.sender_scope, claim.legacy_candidates, claim.auto, claim.confirm_resend],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        ) {
            Ok(row) => Some(row),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(e) => return Err(e.to_string()),
        };
        if let Some((http_status, response_json, created_ts)) = done_other {
            if now - created_ts < SMS_AUTO_DEDUP_WINDOW_SECS {
                // Explicit IDs remain intentional independent sends, except
                // an immediate collision with a no-ID submission. Do not
                // invent a persistent ledger alias for a different request.
                if claim.auto { return Ok(replay(http_status, &response_json)); }
                return Ok(ClaimOutcome::RecentDuplicate);
            }
        }
    }

    // When an old 5.8 bound request used a noncanonical whitespace hash
    // or the cache disappeared, the original ledger still supplies a safe
    // no-ID replay in the short automatic duplicate window. Never infer
    // sender-number verification from a historical missing sender_scope.
    if claim.auto {
        let recent: Option<(String,String,Option<i64>,String)> = conn.query_row(
            "SELECT request_key,status,created_ts,sender_scope FROM sms_sent
             WHERE device_id=?1 AND slot=?2 AND phone=?3 AND content=?4 AND created_ts>?7
             AND (sender_scope=?5 OR (sender_scope='' AND COALESCE(instance_id,'')=?6))
             ORDER BY id DESC LIMIT 1",
            rusqlite::params![device_id,claim.slot,claim.phone,claim.content,claim.sender_scope,claim.actual_instance,now-SMS_AUTO_DEDUP_WINDOW_SECS],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
        ).optional().map_err(|e|e.to_string())?;
        if let Some((key,status,created,scope))=recent {
            let status=ledger_status(&status,created,now.saturating_sub(lease));
            return Ok(ClaimOutcome::Replay(200,json!({
                "ok": matches!(status,"accepted"|"sent"|"delivered"),"status":status,
                "deviceId":device_id,"slot":claim.slot,"request_key":key,"deduplicated":true,
                "sender_binding_unverified":scope.is_empty(),"recovered_from_unknown":false,"finalize_failed":false
            })));
        }
    }

    match conn.execute(
        "INSERT INTO comm_sms_requests(request_key,fingerprint,device_id,status,created_ts,updated_ts,dedupe_fingerprint,sender_scope,claim_generation)
         VALUES(?1,?2,?3,'pending',?4,?4,?5,?6,?7)",
        rusqlite::params![claim.key, claim.fingerprint, device_id, now, claim.legacy_fingerprint, claim.sender_scope, claim.generation],
    ) {
        Ok(_) => Ok(ClaimOutcome::Claimed {
            recovered_from_unknown,
        }),
        Err(e) if e.to_string().contains("UNIQUE") || e.to_string().contains("unique") => {
            Ok(ClaimOutcome::InFlight)
        }
        Err(e) => Err(e.to_string()),
    }
}

/// v5.2.1（P1-4）：finalize 失败不忽略。返回 false 时调用方须
/// 审计 + 响应标记 finalize_failed；pending 行保留，租约内重试
/// 得 409（不重复下发），租约过期转 unknown 可恢复。
fn sms_finalize(state: &AppState, claim: &SmsClaim, http_status: u16, body: &Value) -> bool {
    match db_exec(
        state,
        "UPDATE comm_sms_requests SET status='done',http_status=?2,response_json=?3,updated_ts=?4
         WHERE request_key=?1 AND status='pending' AND claim_generation=?5",
        &[
            &claim.key,
            &(http_status as i64),
            &body.to_string(),
            &now_ts(),
            &claim.generation,
        ],
    ) {
        Ok(1) => true,
        Ok(n) => {
            eprintln!(
                "短信 finalize 未命中 pending 行（rows={n}，key 前缀={}）",
                claim.key.chars().take(12).collect::<String>()
            );
            false
        }
        Err(e) => {
            eprintln!("短信 finalize 失败（pending 保留待租约恢复）: {e}");
            false
        }
    }
}

fn sms_release(state: &AppState, claim: &SmsClaim) {
    // 未下发即被拒绝（限流/设备不存在等）：释放占位，允许稍后重试。
    // 释放失败不忽略：pending 留待租约过期转 unknown，stderr 留痕。
    if let Err(e) = db_exec(
        state,
        "DELETE FROM comm_sms_requests WHERE request_key=?1 AND status='pending' AND claim_generation=?2",
        &[&claim.key,&claim.generation],
    ) {
        eprintln!("短信占位释放失败（pending 待租约过期回收）: {e}");
    }
}

// ---------- v1.2 B 路：sms_sent 发送记录 ----------

static SMS_SENT_SEQ: AtomicU64 = AtomicU64::new(0);

/// 发送记录 request_key：有 client_request_id 用原值（与 502 tid 关联
/// 口径一致）；无则生成唯一键。幂等重放走 comm_sms_requests 回放、
/// 不进下发路径，故不会重复建行；ON CONFLICT DO NOTHING 再兜底。
fn sms_sent_request_key(client_request_id: &Option<String>, fingerprint: &str) -> String {
    match client_request_id {
        Some(id) => id.clone(),
        None => {
            let seq = SMS_SENT_SEQ.fetch_add(1, Ordering::SeqCst);
            format!(
                "gen-{}-{seq}-{}",
                now_ts(),
                &fingerprint[..12.min(fingerprint.len())]
            )
        }
    }
}

/// DB 初始化已创建 sms_sent。插入失败或未写入时禁止下发。
fn sms_sent_insert_dispatched(
    state: &AppState,
    request_key: &str,
    dev: &DeviceRecord,
    slot: i64,
    phone: &str,
    content: &str,
    claim: &SmsClaim,
) -> bool {
    // Hold the same DB lock used for claim/sweep: after waiting for the device
    // and performing identity preflight, an expired/replaced claimant cannot
    // create its ledger row or dispatch. Once inserted, the durable ledger
    // protects against any later claim even if the cache lease expires.
    let conn=state.db.lock_conn();
    let cutoff=now_ts().saturating_sub(sms_pending_lease_secs(state));
    matches!(conn.execute(
        "INSERT INTO sms_sent(request_key,device_id,slot,phone,content,status,detail,created_ts,updated_ts,instance_id,dev_id_text,request_fingerprint,sender_scope)
         SELECT ?1,?2,?3,?4,?5,'dispatched','已下发设备，等待受理确认',?6,?6,?7,?8,?9,?10
         WHERE EXISTS(SELECT 1 FROM comm_sms_requests WHERE request_key=?11 AND claim_generation=?12 AND status='pending' AND created_ts>=?13)",
        rusqlite::params![request_key,dev.id,slot,phone,content,now_ts(),dev.instance_id,dev.dev_id,
            claim.fingerprint,claim.sender_scope,claim.key,claim.generation,cutoff],
    ), Ok(1))
}

/// 下发结果推进状态：只从 dispatched 推进。若 502/503 推送已抢先把
/// 状态推进到 sent/delivered/failed，本更新不回退（推送证据更强）。
fn sms_sent_finish(state: &AppState, request_key: &str, status: &str, detail: &str) -> bool {
    // 推送回执优先。只有核实记录已被推进，才允许 UPDATE 命中 0 行。
    let conn = state.db.lock_conn();
    match conn.execute(
        "UPDATE sms_sent SET status=?2, detail=?3, updated_ts=?4
         WHERE request_key=?1 AND status IN ('dispatched','unknown')",
        rusqlite::params![request_key, status, detail, now_ts()],
    ) {
        Ok(1) => true,
        Ok(0) => conn
            .query_row(
                "SELECT status IN ('sent','delivered','failed') FROM sms_sent WHERE request_key=?1",
                [request_key],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false),
        _ => false,
    }
}

// Keep older clients working, but never discard a supplied confirmation binding.
pub(crate) fn verify_instance(dev: &DeviceRecord, body: &Value) -> ApiResult<()> {
    if let Some(expected) = body.get("expected_instance_id") {
        if dev.instance_id.is_empty() || expected.as_str() != Some(dev.instance_id.as_str()) {
            return Err(ApiError::bad_request("设备身份已变化，请刷新后重新选择"));
        }
    }
    Ok(())
}

fn verify_batch_instances(slots: &[Slot], body: &Value) -> ApiResult<()> {
    let Some(expected) = body.get("expected_instances") else {
        return Ok(());
    };
    if expected.as_object().map(|m| m.len()) != Some(slots.len())
        || slots.iter().any(|slot| match slot {
            Slot::Missing(_) => true,
            Slot::Device(dev) => {
                dev.instance_id.is_empty()
                    || expected.get(dev.id.to_string()).and_then(Value::as_str)
                        != Some(dev.instance_id.as_str())
            }
        })
    {
        return Err(ApiError::bad_request("设备身份已变化，请刷新并重新确认"));
    }
    Ok(())
}

// Recheck after waiting for the per-device write lock. A batch may have
// queued this target before a rescan moved it to a different address.
pub(crate) fn same_target(state: &AppState, dev: &DeviceRecord) -> bool {
    matches!(state.db.get_device(dev.id), Ok(Some(current)) if
        !dev.instance_id.is_empty() && dev.instance_id == current.instance_id &&
        dev.dev_id == current.dev_id && dev.mac == current.mac &&
        dev.ip == current.ip && dev.port == current.port &&
        dev.user == current.user && dev.passwd == current.passwd)
}

/// 发送前以当前设备行校验卡槽。旧调用未传号码时仍兼容无心跳信息的设备。
fn verify_sender(state: &AppState, dev: &DeviceRecord, slot: i64, body: &Value) -> ApiResult<()> {
    verify_instance(dev, body)?;
    let (number, status) = if slot == 1 {
        (&dev.sim1number, &dev.sim1_status)
    } else {
        (&dev.sim2number, &dev.sim2_status)
    };
    let expected = body.get("expected_number");
    let online = expected.is_none()
        || dev.derived_status_window(now_ts(), state.config.heartbeat_window_secs) == "online";
    if !crate::devices::sim_availability(status, online).1 {
        return Err(ApiError::bad_request("所选设备或卡槽不可用，请重新选择"));
    }
    if let Some(expected) = expected {
        if number.trim().is_empty() || expected.as_str().map(str::trim) != Some(number.trim()) {
            return Err(ApiError::bad_request("所选卡槽号码已变化，请重新选择"));
        }
    }
    Ok(())
}

/// POST /api/sms/send-direct {deviceId, phone, content, slot,
/// client_request_id?}
/// 设备业务失败真实状态码不假成功；同 client_request_id 不重复下发；
/// 审计不记内容。内容经设备 GET query 下发的风险见模块头。
async fn sms_send_direct(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    // 仅为下发前明确拒绝的提交标记未下发。查询错误不能覆盖原发送结果。
    let body = parse_body(&body)?;
    let query = body.get("replay_only").and_then(Value::as_bool) == Some(true);
    match sms_submit(state, addr, body).await {
        Err(err)
            if !query
                && matches!(
                    err.status,
                    StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::TOO_MANY_REQUESTS
                ) =>
        {
            Ok((
                err.status,
                Json(json!({"ok":false, "status":"not_dispatched", "detail":err.detail})),
            )
                .into_response())
        }
        other => other,
    }
}

async fn sms_submit(state: Arc<AppState>, addr: ClientIp, body: Value) -> ApiResult<Response> {
    let ip = addr.0.clone();
    let device_id = parse_device_id(&body)?;
    let slot = parse_slot(&body)?;
    let phone = phone_field(&body)?;
    let content = match body.get("content") {
        Some(Value::String(s)) => {
            let c = s.trim().to_string();
            if c.is_empty() {
                return Err(ApiError::bad_request("短信内容不能为空"));
            }
            if c.chars().count() > SMS_MAX_LEN {
                return Err(ApiError::bad_request(format!(
                    "短信内容超出长度限制（最多{SMS_MAX_LEN}字）"
                )));
            }
            c
        }
        _ => return Err(ApiError::bad_request("短信内容不能为空")),
    };
    let client_request_id = match body
        .get("client_request_id")
        .or_else(|| body.get("clientRequestId"))
    {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let s = s.trim().to_string();
            if s.is_empty() || s.chars().count() > 128 || s.chars().any(|c| c.is_control()) {
                return Err(ApiError::bad_request("client_request_id 不合法"));
            }
            Some(s)
        }
        Some(_) => return Err(ApiError::bad_request("client_request_id 不合法")),
    };
    ensure_tables(&state).map_err(|_| ApiError::internal("服务器内部错误"))?;
    // A request identifier validates the caller's supplied binding; a
    // separate scope deduplicates concurrent legacy and modern submissions.
    let legacy_fingerprint = sha256_hex(&format!("{device_id}|{slot}|{phone}|{content}"));
    let bound = body.get("expected_instance_id").is_some() || body.get("expected_number").is_some();
    for key in ["expected_instance_id", "expected_number"] {
        if body.get(key).is_some_and(|v| !v.as_str().is_some_and(|s| !s.trim().is_empty())) {
            return Err(ApiError::bad_request("发送卡身份参数不合法"));
        }
    }
    let expected_instance = body.get("expected_instance_id").and_then(Value::as_str).map(str::to_owned);
    let expected_number = body.get("expected_number").and_then(Value::as_str).map(str::trim);
    let fingerprint = if bound {
        sha256_hex(&json!(["sender-v2", device_id, slot, phone, content,
            body.get("expected_instance_id"), expected_number]).to_string())
    } else { legacy_fingerprint.clone() };
    let raw_fingerprint = if bound {
        sha256_hex(&json!(["sender-v2", device_id, slot, phone, content,
            body.get("expected_instance_id"), body.get("expected_number")]).to_string())
    } else { legacy_fingerprint.clone() };
    let current = state.db.get_device(device_id).map_err(|_| ApiError::internal("读取设备失败"))?;
    let sender_scope = current.as_ref().map(|d| sms_sender_scope(d, slot)).unwrap_or_default();
    let mut candidates = vec![legacy_fingerprint.clone(), fingerprint.clone(), raw_fingerprint.clone()];
    if let Some(dev) = &current {
        let num = if slot == 1 { &dev.sim1number } else { &dev.sim2number };
        for (inst, number) in [(Some(dev.instance_id.as_str()), Some(num.trim())),
            (Some(dev.instance_id.as_str()), None), (None, Some(num.trim()))] {
            candidates.push(sha256_hex(&json!(["sender-v2",device_id,slot,phone,content,inst,number]).to_string()));
        }
    }
    let claim = SmsClaim {
        key: client_request_id.as_ref().map(|id|format!("cid:{id}")).unwrap_or_else(||format!("auto:{fingerprint}:{sender_scope}")),
        auto: client_request_id.is_none(),
        fingerprint,
        raw_fingerprint,
        legacy_fingerprint,
        sender_scope,
        legacy_candidates: serde_json::to_string(&candidates).map_err(|_| ApiError::internal("服务器内部错误"))?,
        bound,
        expected_instance,
        actual_instance: current.as_ref().map(|dev|dev.instance_id.clone()).unwrap_or_default(),
        slot,
        phone:phone.clone(),
        content:content.clone(),
        confirm_resend: client_request_id.is_some() && body.get("confirm_resend")==Some(&Value::Bool(true))
            && body.get("replay_only")!=Some(&Value::Bool(true)),
        generation: crate::db::new_instance_id(),
    };
    // UI 重试只查询，不会在租约过期或服务重启后重复下发。
    if body.get("replay_only").and_then(Value::as_bool) == Some(true) {
        let key = client_request_id
            .as_deref()
            .ok_or_else(|| ApiError::bad_request("查询结果需要原请求号"))?;
        let conn = state.db.lock_conn();
        // A service restart can leave a dispatched ledger row behind.
        // Use the same lease as sms_claim without waiting for another send
        // or writing to the ledger; a later receipt can still settle it.
        let cutoff = now_ts().saturating_sub(sms_pending_lease_secs(&state));
        let (status, unverified) = match conn.query_row(
            "SELECT status,created_ts,request_fingerprint,COALESCE(instance_id,'') FROM sms_sent WHERE request_key=?1 AND device_id=?2 AND slot=?3 AND phone=?4 AND content=?5",
            rusqlite::params![key,device_id,slot,phone,content],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?)),
        ) {
            Ok((s, created,binding,instance)) => match replay_binding(&claim,&binding,&instance) {
                Some(unverified) => (ledger_status(&s,created,cutoff).to_string(),unverified),
                None => ("unknown".to_string(),false),
            },
            Err(rusqlite::Error::QueryReturnedNoRows) => ("unknown".to_string(),false),
            Err(_) => return Err(ApiError::internal("读取发送记录失败")),
        };
        return Ok(Json(json!({
            "ok":matches!(status.as_str(), "accepted" | "sent" | "delivered"),
            "status":status, "deduplicated":true, "deviceId":device_id, "slot":slot, "sender_binding_unverified":unverified
        }))
        .into_response());
    }
    let recovered_from_unknown = match sms_claim(&state, &claim, device_id)
        .map_err(|_| ApiError::internal("服务器内部错误"))?
    {
        ClaimOutcome::Replay(status, replay) => {
            audit(
                &state,
                "sms_send",
                Some(device_id),
                &ip,
                &format!(
                    "slot={slot} phone={} len={} deduplicated",
                    mask_phone(&phone),
                    content.chars().count()
                ),
            );
            let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            return Ok((status, Json(replay)).into_response());
        }
        ClaimOutcome::InFlight => {
            // 租约内在途去重：status=pending 与发送结果 status
            // （accepted/failed/unknown）分开，前端勿报已发送/失败。
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({
                    "ok": false, "status": "pending", "deduplicated": true,
                    "dispatched": false,
                    "detail": "相同短信正在发送中，本次未下发，请查询原记录"
                })),
            )
                .into_response());
        }
        ClaimOutcome::RecentDuplicate => {
            return Ok((StatusCode::CONFLICT,Json(json!({
                "ok":false,"status":"unknown","deduplicated":true,"dispatched":false,
                "detail":"近期相同短信已提交，本次未下发，请先核实发送记录"
            }))).into_response());
        }
        ClaimOutcome::UnresolvedEarlier => {
            return Ok((StatusCode::CONFLICT,Json(json!({
                "ok":false,"status":"unknown","deduplicated":true,"dispatched":false,
                "detail":"相同短信曾经下发但结果尚未确认，本次未下发；核实记录后如确需再发，请明确确认新请求"
            }))).into_response());
        }
        ClaimOutcome::Conflict => {
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({
                    "ok": false, "status": "conflict", "deduplicated": false,
                    "detail": "client_request_id 已用于不同短信内容"
                })),
            )
                .into_response());
        }
        ClaimOutcome::Claimed {
            recovered_from_unknown,
        } => recovered_from_unknown,
    };
    if let Err(e) = rate_gate(
        &state,
        "sms",
        &format!("sms:{device_id}"),
        SMS_RATE_LIMIT,
        "发送过于频繁，请稍后再试",
    ) {
        sms_release(&state, &claim);
        audit(
            &state,
            "sms_send",
            Some(device_id),
            &ip,
            &format!("slot={slot} phone={} rejected: rate", mask_phone(&phone)),
        );
        return Err(e);
    }
    let dev = match get_device_or_404(&state, device_id, "设备不存在") {
        Ok(d) => d,
        Err(e) => {
            sms_release(&state, &claim);
            return Err(e);
        }
    };
    // Do not leave a claimed SMS waiting indefinitely behind a long OTA.
    let Ok(_guard) = tokio::time::timeout(
        Duration::from_secs(5),
        crate::db::device_write_lock(dev.id).lock_owned(),
    )
    .await
    else {
        sms_release(&state, &claim);
        return Err(ApiError::bad_request("设备正忙，短信未下发，请稍后重试"));
    };
    let dev = match get_device_or_404(&state, device_id, "设备不存在") {
        Ok(fresh) if fresh.instance_id == dev.instance_id && !dev.instance_id.is_empty() => fresh,
        _ => {
            sms_release(&state, &claim);
            return Err(ApiError::bad_request(
                "设备身份已变化，短信未下发，请重新选择",
            ));
        }
    };
    if let Err(e) = verify_sender(&state, &dev, slot, &body) {
        sms_release(&state, &claim);
        return Err(e);
    }
    if claim.sender_scope != sms_sender_scope(&dev, slot) {
        sms_release(&state, &claim);
        return Err(ApiError::bad_request("发送卡身份已变化，短信未下发，请重新选择"));
    }
    if let Err(e) = crate::devices::verify_physical_target(&state, &dev).await {
        sms_release(&state, &claim);
        return Ok((e.status,Json(json!({"ok":false,"status":"not_dispatched","detail":e.detail}))).into_response());
    }
    // v1.2 B 路：真正下发前落发送记录（dispatched）。限流/设备不存在
    // 等未下发拒绝不建行；幂等重放已在上方回放、不重复建行。
    let sent_request_key = sms_sent_request_key(&client_request_id, &claim.fingerprint);
    if !sms_sent_insert_dispatched(&state, &sent_request_key, &dev, slot, &phone, &content, &claim) {
        sms_release(&state, &claim);
        audit(
            &state,
            "sms_send",
            Some(device_id),
            &ip,
            "not_dispatched: ledger insert failed",
        );
        return Ok((StatusCode::SERVICE_UNAVAILABLE,Json(json!({
            "ok":false, "status":"not_dispatched", "detail":"无法保存发送记录，短信未下发，请检查数据库后重试"
        }))).into_response());
    }
    let uri = format!(
        "/mgr?a=sendsms&sid={slot}&phone={}&content={}",
        pct_encode(&phone),
        pct_encode(&content)
    );
    let outcome = digest_req(&state, &dev, "GET", &uri, None, ctrl_timeout(&state)).await;
    // sent_status：accepted=设备受理（等 502 确认提交运营商）/
    // failed=明确失败 / unknown=无法确认（超时/应答异常，可能已发出）。
    let (http_status, response_body, sent_status, sent_detail) = match outcome {
        Ok((200, text)) => match parse_json_body(&text) {
            // 原版严格判定：success===true 才成功
            Some(v) if v.get("success") == Some(&Value::Bool(true)) => (
                200,
                json!({"ok": true, "deviceId": device_id, "slot": slot, "deduplicated": false,
                       "request_key": sent_request_key, "status": "accepted"}),
                "accepted",
                "设备已受理，等待 502 确认提交运营商".to_string(),
            ),
            Some(v) if v.get("success") == Some(&Value::Bool(false)) => (
                502,
                json!({"ok": false, "detail": "设备返回发送失败",
                       "request_key": sent_request_key, "status": "failed"}),
                "failed",
                "设备返回发送失败（success=false）".to_string(),
            ),
            _ => (
                502,
                json!({"ok": false, "detail": "设备返回异常，无法确认发送结果",
                       "request_key": sent_request_key, "status": "unknown"}),
                "unknown",
                "设备返回异常，无法确认发送结果".to_string(),
            ),
        },
        Ok((status, _)) if (500..600).contains(&status) => (
            502,
            json!({"ok": false, "detail": format!("设备返回服务错误 (HTTP {status})，发送结果未确认"),
                   "request_key": sent_request_key, "status": "unknown"}),
            "unknown",
            format!("设备返回服务错误 (HTTP {status})，发送结果未确认"),
        ),
        Ok((status, _)) => (
            502,
            json!({"ok": false, "detail": format!("设备通信失败 (HTTP {status})"),
                   "request_key": sent_request_key, "status": "failed"}),
            "failed",
            format!("设备通信失败 (HTTP {status})"),
        ),
        Err(e) => {
            let sent_status = match &e {
                // 超时/连接中断/应答畸形：命令可能已执行，结果未知。
                CtrlError::Timeout
                | CtrlError::UnknownOutcome(_)
                | CtrlError::Connect(_)
                | CtrlError::Malformed(_) => "unknown",
                _ => "failed",
            };
            let api = ctrl_error_to_api(e);
            let detail = api.detail.clone();
            (
                api.status.as_u16(),
                json!({"ok": false, "detail": api.detail,
                       "request_key": sent_request_key, "status": sent_status}),
                sent_status,
                detail,
            )
        }
    };
    // v5.2.1（P1-4）：恢复重发标记进响应与回放体；finalize 失败
    // 不忽略——审计 + finalize_failed 标记（设备结果本身不变，
    // pending 留待租约过期后核对台账，租约内重试 409 不重发）。
    let mut response_body = response_body;
    if let Some(obj) = response_body.as_object_mut() {
        obj.insert(
            "recovered_from_unknown".into(),
            json!(recovered_from_unknown),
        );
        obj.insert("finalize_failed".into(), json!(false));
    }
    if sent_status == "accepted" {
        let _ = state.db.touch_instance(&dev, now_ts(), "probe");
    }
    let ledger_ok = sms_sent_finish(&state, &sent_request_key, sent_status, &sent_detail);
    if !ledger_ok {
        response_body["finalize_failed"] = json!(true);
    }
    let finalize_ok = sms_finalize(&state, &claim, http_status, &response_body);
    let finalize_failed = !ledger_ok || !finalize_ok;
    if finalize_failed {
        if let Some(obj) = response_body.as_object_mut() {
            obj.insert("finalize_failed".into(), json!(true));
        }
    }
    audit(
        &state,
        "sms_send",
        Some(device_id),
        &ip,
        &format!(
            "slot={slot} phone={} len={} status={http_status} sent_status={sent_status} recovered_from_unknown={recovered_from_unknown} finalize_failed={finalize_failed}",
            mask_phone(&phone),
            content.chars().count()
        ),
    );
    let status = StatusCode::from_u16(http_status).unwrap_or(StatusCode::BAD_GATEWAY);
    Ok((status, Json(response_body)).into_response())
}

// ---------- 2. 拨号 POST /api/tel/dial ----------

fn int_field(body: &Value, key: &str, default: i64) -> ApiResult<i64> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(n)) => n
            .as_i64()
            .ok_or_else(|| ApiError::bad_request("请求体格式错误")),
        Some(Value::String(s)) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| ApiError::bad_request("请求体格式错误")),
        Some(_) => Err(ApiError::bad_request("请求体格式错误")),
    }
}

/// POST /api/tel/dial {deviceId, slot, phone, tts?, duration?,
/// tts_times?, tts_pause?, after_action?}
/// 复用 ctrl 层 teldial（token 失效刷新重试一次、code 严格判定）；
/// duration 下限钳制 10（原版）、上限 3600；TTS ≤500 字。
async fn tel_dial(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = addr.0.clone();
    let body = parse_body(&body)?;
    let device_id = parse_device_id(&body)?;
    let slot = parse_slot(&body)?;
    let phone = phone_field(&body)?;
    let tts = match body.get("tts") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => {
            let t = s.trim().to_string();
            if t.chars().count() > TTS_MAX_LEN {
                return Err(ApiError::bad_request(format!(
                    "TTS 文本超出长度限制（最多{TTS_MAX_LEN}字）"
                )));
            }
            t
        }
        Some(_) => return Err(ApiError::bad_request("请求体格式错误")),
    };
    let duration_raw = int_field(&body, "duration", 175)?;
    if duration_raw > DURATION_MAX {
        return Err(ApiError::bad_request(format!(
            "duration 不得超过 {DURATION_MAX} 秒"
        )));
    }
    let duration = duration_raw.max(10); // 原版下限钳制
    let tts_times = int_field(&body, "tts_times", 2)?;
    let tts_pause = int_field(&body, "tts_pause", 1)?;
    let after_action = int_field(&body, "after_action", 1)?;
    if !(0..=20).contains(&tts_times) {
        return Err(ApiError::bad_request("tts_times 必须在 0-20 之间"));
    }
    if !(0..=60).contains(&tts_pause) {
        return Err(ApiError::bad_request("tts_pause 必须在 0-60 之间"));
    }
    if !(0..=99).contains(&after_action) {
        return Err(ApiError::bad_request("after_action 不合法"));
    }
    rate_gate(
        &state,
        "dial",
        &format!("dial:{device_id}"),
        DIAL_RATE_LIMIT,
        "拨号过于频繁，请稍后再试",
    )?;
    let before = get_device_or_404(&state, device_id, "设备不存在")?;
    let _guard = tokio::time::timeout(
        Duration::from_secs(5),
        crate::db::device_write_lock(device_id).lock_owned(),
    )
    .await
    .map_err(|_| ApiError::bad_request("设备正忙，拨号未下发，请稍后重试"))?;
    let dev = get_device_or_404(&state, device_id, "设备不存在")?;
    if before.instance_id.is_empty() || dev.instance_id != before.instance_id {
        return Err(ApiError::bad_request(
            "设备身份已变化，拨号未下发，请重新选择",
        ));
    }
    verify_sender(&state, &dev, slot, &body)?;
    crate::devices::verify_physical_target(&state, &dev).await?;
    let params: Vec<String> = vec![
        slot.to_string(),
        phone.clone(),
        duration.to_string(),
        tts.clone(),
        tts_times.to_string(),
        tts_pause.to_string(),
        after_action.to_string(),
    ];
    let pref: Vec<&str> = params.iter().map(|s| s.as_str()).collect();
    // v5.1.1（03）：透传设备 type/code 并按冻结契约分类状态：
    // 401+code0=accepted（仅受理）/ 402+code0=completed / code!=0=failed /
    // 无 type 或形态不明=unknown（不得报 completed）。
    // ok 仅表示「未明确失败」（accepted/completed 为 true），前端须按 status 展示。
    match state
        .ctrl
        .call_typed(&dev.to_target(), "teldial", &pref)
        .await
    {
        Ok(outcome) => {
            if let Err(e) = crate::devices::verify_response_identity(&state,&dev,&outcome) {
                return Ok((StatusCode::BAD_GATEWAY,Json(json!({
                    "ok":false,"status":"unknown","detail":e.detail,"deviceId":device_id,"slot":slot
                }))).into_response());
            }
            let status = outcome.call_status();
            if matches!(status, CallStatus::Accepted | CallStatus::Completed) {
                let _ = state.db.touch_instance(&dev, now_ts(), "probe");
            }
            let message = if !outcome.note.is_empty() {
                outcome.note.clone()
            } else {
                match status {
                    CallStatus::Accepted => {
                        "设备已受理拨号，等待执行结果确认（不代表对方已接通）".to_string()
                    }
                    CallStatus::Completed => "设备已完成拨号命令（不代表对方已接通）".to_string(),
                    _ => "设备应答形态不明，拨号结果未确认".to_string(),
                }
            };
            audit(
                &state,
                "tel_dial",
                Some(device_id),
                &ip,
                &format!(
                    "slot={slot} phone={} duration={duration} tts_len={} status={} type={:?} code={}",
                    mask_phone(&phone),
                    tts.chars().count(),
                    status.as_str(),
                    outcome.device_type,
                    outcome.code
                ),
            );
            Ok(json_ok(json!({
                "ok": matches!(status, CallStatus::Accepted | CallStatus::Completed),
                "status": status.as_str(),
                "deviceId": device_id,
                "device_id": device_id,
                "slot": slot,
                "device_type": outcome.device_type,
                "device_code": outcome.code,
                "code": outcome.code,
                "note": outcome.note,
                "message": message,
                "resp": redact_value(&outcome.raw),
            })))
        }
        Err(f) => {
            let status = f.call_status();
            let detail = ctrl_error_detail(&f.error);
            audit(
                &state,
                "tel_dial",
                Some(device_id),
                &ip,
                &format!(
                    "slot={slot} phone={} duration={duration} tts_len={} status={} type={:?} code={:?} failed: {}",
                    mask_phone(&phone),
                    tts.chars().count(),
                    status.as_str(),
                    f.device_type,
                    f.code,
                    detail
                ),
            );
            let api = ctrl_error_to_api(f.error);
            Ok((
                api.status,
                Json(json!({
                    "ok": false,
                    "status": status.as_str(),
                    "deviceId": device_id,
                    "device_id": device_id,
                    "slot": slot,
                    "device_type": f.device_type,
                    "device_code": f.code,
                    "code": f.code,
                    "note": f.note,
                    "message": detail,
                    "detail": detail,
                })),
            )
                .into_response())
        }
    }
}

// ---------- 3. WiFi 批量 preview + 执行 ----------

fn parse_wifi_fields(body: &Value) -> ApiResult<(String, String)> {
    let ssid = match body.get("ssid") {
        Some(Value::String(s)) => s.clone(),
        _ => return Err(ApiError::bad_request("ssid required")),
    };
    if ssid.is_empty() || ssid.len() > 32 || ssid.chars().any(|c| c.is_control()) {
        return Err(ApiError::bad_request("ssid 不能为空且不得超过 32 字节"));
    }
    let pwd = match body.get("pwd").or_else(|| body.get("password")) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err(ApiError::bad_request("请求体格式错误")),
    };
    // WPA 口令 8-63；空表示开放网络（原版无校验，此处收紧）
    if !pwd.is_empty() && !(8..=63).contains(&pwd.chars().count()) {
        return Err(ApiError::bad_request(
            "WiFi 密码长度必须为 8-63 位（开放网络留空）",
        ));
    }
    if pwd.chars().any(|c| c.is_control()) {
        return Err(ApiError::bad_request("WiFi 密码含非法字符"));
    }
    Ok((ssid, pwd))
}

static PREVIEW_SEQ: AtomicU64 = AtomicU64::new(0);

/// POST /api/devices/batch/wifi/preview {device_ids, ssid, pwd}
/// 返回确认集快照（设备集 + ssid，密码不回显）与 preview_id；
/// 执行必须带 preview_id 且集合一致。当前 WiFi 读失败显式 (未知)。
async fn wifi_preview(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = addr.0.clone();
    let body = parse_body(&body)?;
    let ids = parse_batch_ids(&body)?;
    let (ssid, pwd) = parse_wifi_fields(&body)?;
    ensure_tables(&state).map_err(|_| ApiError::internal("服务器内部错误"))?;

    let slots = resolve_slots(&state, &ids)?;
    verify_batch_instances(&slots, &body)?;
    // v5.1.1（01）：预览保存每台身份（instance_id+dev_id/mac），执行前整批核对。
    let identities: Vec<DeviceIdentity> = slots
        .iter()
        .map(|slot| match slot {
            Slot::Device(dev) => capture_identity(&state, dev),
            Slot::Missing(id) => DeviceIdentity {
                id: *id,
                instance_id: String::new(),
                dev_id: String::new(),
                mac: String::new(),
                missing: true,
            },
        })
        .collect();
    let state2 = state.clone();
    let ssid2 = ssid.clone();
    let results = run_batch(
        slots,
        BATCH_CONCURRENCY,
        BATCH_STAGGER_MS,
        |id| {
            json!({
                "id": id, "ip": "", "alias": "", "grp": "",
                "current_wifi": "(未知)", "new_wifi": "",
                "status": "missing", "ok": false, "error": "设备不存在"
            })
        },
        move |dev| {
            let state = state2.clone();
            let ssid = ssid2.clone();
            async move {
                let _guard=crate::db::device_write_lock(dev.id).lock_owned().await;
                if !same_target(&state,&dev) {
                    return json!({"id":dev.id,"ip":dev.ip,"ok":false,"status":"identity_changed","current_wifi":"(未知)","new_wifi":ssid,"error":"设备身份已变化，请重新选择"});
                }
                if let Err(e)=crate::devices::verify_physical_target(&state,&dev).await {
                    if e.status==StatusCode::CONFLICT {
                        return json!({"id":dev.id,"ip":dev.ip,"ok":false,"status":"identity_changed","current_wifi":"(未知)","new_wifi":ssid,"error":e.detail});
                    }
                    // Preview may reveal no current SSID; execution still
                    // independently requires an authenticated identity check.
                    return json!({"id":dev.id,"ip":dev.ip,"alias":dev.alias,"grp":dev.grp,
                        "ok":true,"status":"preview","current_wifi":"(未知)","new_wifi":ssid});
                }
                let current =
                    match get_html_data_index(&state, &dev, &["WIFI_NAME", "WIFI_DBM"]).await {
                        Ok(data) => {
                            let name = data.get("WIFI_NAME").and_then(Value::as_str).map(crate::devices::decode_ssid).unwrap_or_default();
                            if name.is_empty() {
                                "(未知)".to_string()
                            } else {
                                name
                            }
                        }
                        Err(CtrlError::Blocked(detail)) => return json!({"id":dev.id,"ip":dev.ip,"ok":false,"status":"identity_changed","current_wifi":"(未知)","new_wifi":ssid,"error":detail}),
                        Err(_) => "(未知)".to_string(),
                    };
                json!({
                    "id": dev.id, "ip": dev.ip, "alias": dev.alias,
                    "grp": if dev.grp.trim().is_empty() { "auto" } else { dev.grp.trim() },
                    "current_wifi": current, "new_wifi": ssid,
                    "status": "preview", "ok": true
                })
            }
        },
    )
    .await;
    let results: Vec<Value> = results
        .into_iter()
        .map(|mut r| {
            if r["new_wifi"] == json!("") {
                r["new_wifi"] = json!(ssid);
            }
            r
        })
        .collect();

    let now = now_ts();
    let seq = PREVIEW_SEQ.fetch_add(1, Ordering::SeqCst);
    let preview_id = sha256_hex(&format!(
        "{now}|{seq}|{}|{ssid}|{}",
        ids.iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(","),
        std::process::id()
    ))[..32]
        .to_string();
    // 密码只存加盐哈希（preview_id 作盐），不落明文、不回显
    let pwd_hash = sha256_hex(&format!("{preview_id}|{pwd}"));
    let identities_json =
        json!(identities.iter().map(identity_to_json).collect::<Vec<_>>()).to_string();
    db_exec(
        &state,
        "INSERT INTO comm_wifi_previews(preview_id,device_ids_json,ssid,pwd_hash,used,created_ts,expires_ts,identities_json)
         VALUES(?1,?2,?3,?4,0,?5,?6,?7)",
        &[
            &preview_id,
            &json!(ids).to_string(),
            &ssid,
            &pwd_hash,
            &now,
            &(now + WIFI_PREVIEW_TTL_SECS),
            &identities_json,
        ],
    )
    .map_err(|_| ApiError::internal("服务器内部错误"))?;
    audit(
        &state,
        "wifi_preview",
        None,
        &ip,
        &format!("count={} ssid={ssid}", ids.len()),
    );
    Ok(json_ok(json!({
        "results": results,
        "preview": true,
        "preview_id": preview_id,
        "device_ids": ids,
        "ssid": ssid,
        "pwd_set": !pwd.is_empty(),
        "expires_in_secs": WIFI_PREVIEW_TTL_SECS,
    })))
}

/// WiFi 单台下发 + askwfstore 回读验证。
/// v5.2.1（P1-2）：下发前逐台复核预览身份（错峰等待之后执行，
/// 整批核对后被替换/删除的设备在此拦截、零写入），并改用复核
/// 时读到的最新设备行下发（目标地址/凭据与已核身份同行）。
async fn wifi_apply_one(
    state: Arc<AppState>,
    dev: DeviceRecord,
    expected: Option<DeviceIdentity>,
    ssid: String,
    pwd: String,
    client_ip: String,
) -> Value {
    // v5.2.1 集成（P1-2）：与扫描落库/删除/配置写入共用 per-device
    // 锁，复核+下发+回读全程持锁，消除复核后被替换的 TOCTOU。
    let _write_guard = crate::db::device_write_lock(dev.id).lock_owned().await;
    let dev = match expected {
        Some(want) => match state.db.get_device(dev.id) {
            Ok(Some(fresh)) if capture_identity(&state, &fresh) == want => fresh,
            _ => {
                audit(
                    &state,
                    "wifi_batch",
                    Some(dev.id),
                    &client_ip,
                    &format!("ssid={ssid} rejected: 逐台复核身份已变化，未下发"),
                );
                return json!({
                    "id": dev.id, "ip": dev.ip, "ok": false, "verified": false,
                    "status": "identity_changed",
                    "error": "设备身份已变化（被替换/删除），该台未下发，请重新预览"
                });
            }
        },
        None => dev,
    };
    if !same_target(&state, &dev) {
        return json!({"id":dev.id,"ip":dev.ip,"ok":false,"verified":false,"status":"identity_changed","error":"设备身份已变化，未下发"});
    }
    if let Err(e) = crate::devices::verify_physical_target(&state, &dev).await {
        return json!({"id":dev.id,"ip":dev.ip,"ok":false,"verified":false,"status":"identity_changed","error":e.detail});
    }
    let uri = format!(
        "/ap?a=apadd&ssid={}&pwd={}",
        pct_encode(&ssid),
        pct_encode(&pwd)
    );
    let result = async {
        let (status, text) =
            digest_req(&state, &dev, "GET", &uri, None, ctrl_timeout(&state)).await?;
        check_write_response(status, &text)?;
        let _ = state.db.touch_instance(&dev, now_ts(), "probe");
        // 仅明确正面应答可认定设备受理；列表只证明 SSID 存在，
        // 尤其同名网络已存在时，不能证明密码已经更新。
        let acknowledged = parse_json_body(&text).is_some_and(|v| {
            v.get("success") == Some(&Value::Bool(true))
                || v.get("code").and_then(Value::as_i64) == Some(0)
        });
        if !acknowledged {
            return Err(CtrlError::UnknownOutcome("WiFi 下发应答未明确受理；密码是否更新未确认".into()));
        }
        let outcome = state
            .ctrl
            .call(&dev.to_target(), "askwfstore", &[])
            .await
            .map_err(|e| {
                CtrlError::UnknownOutcome(format!(
                    "WiFi 已下发但回读失败，结果未确认: {}",
                    ctrl_error_detail(&e)
                ))
            })?;
        crate::devices::verify_response_identity(&state,&dev,&outcome)
            .map_err(|e|CtrlError::UnknownOutcome(e.detail))?;
        // v5.2.1（P1-6 同口径）：askwfstore 形态不明不报 verified；
        // 形态正常且含精确目标 SSID 才算存在回读确认。
        match wifi_store_ssids(&outcome.value) {
            Some(ssids) if ssids.iter().any(|s| s == &ssid) => Ok(()),
            Some(_) => Err(CtrlError::UnknownOutcome(
                "WiFi 下发后回读未发现目标 SSID，结果未确认".into(),
            )),
            None => Err(CtrlError::UnknownOutcome(
                "WiFi 下发后回读 askwfstore 形态不明，结果未确认".into(),
            )),
        }
    }
    .await;
    match result {
        Ok(()) => {
            audit(
                &state,
                "wifi_batch",
                Some(dev.id),
                &client_ip,
                &format!("ssid={ssid} accepted, SSID present; credential unverified"),
            );
            json!({"id": dev.id, "ip": dev.ip, "ok": true, "verified": false,
                   "ssid_present": true, "status": "accepted", "ssid": ssid,
                   "detail": "设备已受理，回读存在该 SSID；密码是否生效未验证"})
        }
        Err(e) => {
            let detail = ctrl_error_detail(&e);
            let status = match &e {
                CtrlError::UnknownOutcome(_) | CtrlError::Timeout => "unconfirmed",
                _ => "failed",
            };
            audit(
                &state,
                "wifi_batch",
                Some(dev.id),
                &client_ip,
                &format!("ssid={ssid} status={status} failed: {detail}"),
            );
            json!({"id": dev.id, "ip": dev.ip, "ok": false, "verified": false,
                   "status": status, "error": detail})
        }
    }
}

/// POST /api/devices/batch/wifi {device_ids, ssid, pwd, preview_id}
/// 执行集必须与 preview 确认集完全一致（设备集/ssid/pwd），
/// 不一致 400 拒绝且不下发；preview_id 单次使用、10 分钟过期。
async fn wifi_batch(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = addr.0.clone();
    let body = parse_body(&body)?;
    let ids = parse_batch_ids(&body)?;
    let (ssid, pwd) = parse_wifi_fields(&body)?;
    let preview_id = match body.get("preview_id").or_else(|| body.get("previewId")) {
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
        _ => {
            audit(
                &state,
                "wifi_batch",
                None,
                &ip,
                &format!("ssid={ssid} rejected: preview_id missing"),
            );
            return Err(ApiError::bad_request(
                "WiFi 批量下发必须先预览确认（preview_id）",
            ));
        }
    };
    ensure_tables(&state).map_err(|_| ApiError::internal("服务器内部错误"))?;
    let stored: Option<(String, String, String, i64, i64, String)> = {
        let conn = state.db.lock_conn();
        match conn.query_row(
            "SELECT device_ids_json,ssid,pwd_hash,used,expires_ts,identities_json
             FROM comm_wifi_previews WHERE preview_id=?1",
            rusqlite::params![preview_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                ))
            },
        ) {
            Ok(row) => Some(row),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(_) => return Err(ApiError::internal("服务器内部错误")),
        }
    };
    let Some((stored_ids_json, stored_ssid, stored_pwd_hash, used, expires_ts, identities_json)) =
        stored
    else {
        return Err(ApiError::bad_request(
            "preview_id 不存在或已失效，请重新预览",
        ));
    };
    if used != 0 {
        return Err(ApiError::bad_request("preview_id 已使用，请重新预览确认"));
    }
    if now_ts() > expires_ts {
        return Err(ApiError::bad_request("预览确认已过期，请重新预览"));
    }
    let stored_ids: Vec<i64> = serde_json::from_str(&stored_ids_json).unwrap_or_default();
    let mut sorted_stored = stored_ids.clone();
    let mut sorted_ids = ids.clone();
    sorted_stored.sort_unstable();
    sorted_ids.sort_unstable();
    let pwd_hash = sha256_hex(&format!("{preview_id}|{pwd}"));
    if sorted_stored != sorted_ids || stored_ssid != ssid || stored_pwd_hash != pwd_hash {
        audit(
            &state,
            "wifi_batch",
            None,
            &ip,
            &format!("ssid={ssid} rejected: 执行集与确认集不一致"),
        );
        return Err(ApiError::bad_request(
            "执行集与预览确认集不一致，已拒绝下发，请重新预览",
        ));
    }
    // v5.1.1（01/兼容-并发）：单条带未使用+未过期条件的 UPDATE 原子抢占，
    // 查受影响行数——并发提交同一预览只有一个获得执行权。
    let claimed = db_exec(
        &state,
        "UPDATE comm_wifi_previews SET used=1 \
         WHERE preview_id=?1 AND used=0 AND expires_ts>=?2",
        &[&preview_id, &now_ts()],
    )
    .map_err(|_| ApiError::internal("服务器内部错误"))?;
    if claimed != 1 {
        return Err(ApiError::bad_request(
            "preview_id 已使用或已过期，请重新预览确认",
        ));
    }
    // v5.1.1（01）：执行前整批身份核对。任一台被替换（同 id 不同
    // instance_id/硬件标识）、消失或预览后新出现 -> 整批拒绝、零写入；
    // 预览已被上方抢占消费，即旧预览失效，须重新预览。
    // 旧版预览无 identities_json 同样拒绝（fail-closed）。
    let stored_identities: Vec<DeviceIdentity> =
        serde_json::from_str::<Vec<Value>>(&identities_json)
            .unwrap_or_default()
            .iter()
            .filter_map(identity_from_json)
            .collect();
    let identity_bad = if stored_identities.len() != stored_ids.len() {
        Some(ids.first().copied().unwrap_or(0))
    } else {
        verify_identities(&state, &stored_identities).err()
    };
    if let Some(bad_id) = identity_bad {
        audit(
            &state,
            "wifi_batch",
            Some(bad_id),
            &ip,
            &format!("ssid={ssid} rejected: 设备身份已变化（id={bad_id}），整批拒绝零写入"),
        );
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "设备身份已变化（设备被替换/消失或预览已失效），已整批拒绝且未下发，请重新预览",
        ));
    }

    let slots = resolve_slots(&state, &ids)?;
    for slot in &slots {
        if let Slot::Missing(id) = slot {
            audit(
                &state,
                "wifi_batch",
                Some(*id),
                &ip,
                &format!("ssid={ssid} failed: 设备不存在"),
            );
        }
    }
    // v5.2.1（P1-2）：预览身份随任务下传，逐台下发前复核
    // （整批核对只覆盖执行开始时刻，错峰/分批期间的替换靠逐台拦截）。
    let identities_by_id: std::collections::HashMap<i64, DeviceIdentity> =
        stored_identities.into_iter().map(|i| (i.id, i)).collect();
    let state2 = state.clone();
    let results = run_batch(
        slots,
        BATCH_CONCURRENCY,
        BATCH_STAGGER_MS,
        |id| {
            json!({"id": id, "ip": "", "ok": false, "verified": false,
                   "status": "failed", "error": "设备不存在"})
        },
        move |dev| {
            let expected = identities_by_id.get(&dev.id).cloned();
            wifi_apply_one(
                state2.clone(),
                dev,
                expected,
                ssid.clone(),
                pwd.clone(),
                ip.clone(),
            )
        },
    )
    .await;
    Ok(batch_response(results))
}

// ---------- 4. SIM 单台 + 批量 ----------

fn parse_sim_fields(body: &Value) -> ApiResult<(String, String)> {
    let parse_one = |key: &str| -> ApiResult<String> {
        match body.get(key) {
            None | Some(Value::Null) => Ok(String::new()),
            Some(Value::String(s)) => {
                let v = s.trim().to_string();
                if v.is_empty() {
                    Ok(v)
                } else {
                    validate_phone(&v)
                        .map_err(|_| ApiError::bad_request(format!("{key} 号码格式不正确")))
                }
            }
            Some(_) => Err(ApiError::bad_request("请求体格式错误")),
        }
    };
    Ok((parse_one("sim1")?, parse_one("sim2")?))
}

// Legacy string pairs replace both slots. New clients must explicitly describe both
// actions. Object values also fail closed against an older server.
fn sim_changes(body: &Value) -> ApiResult<(Option<String>, Option<String>)> {
    if !body["sim1"].is_object() && !body["sim2"].is_object() {
        let (a, b) = parse_sim_fields(body)?;
        return Ok((Some(a), Some(b)));
    }
    let parse = |slot: &Value| -> ApiResult<Option<String>> {
        match slot["action"].as_str() {
            Some("keep") if slot.get("number").is_none() => Ok(None),
            Some("clear") if slot.get("number").is_none() => Ok(Some(String::new())),
            Some("set") => validate_phone(slot["number"].as_str().unwrap_or("")).map(Some),
            _ => Err(ApiError::bad_request("请明确选择每个卡槽的操作")),
        }
    };
    let pair = (parse(&body["sim1"])?, parse(&body["sim2"])?);
    if pair == (None, None) {
        return Err(ApiError::bad_request("未选择要修改的卡槽"));
    }
    Ok(pair)
}

/// SIM 单台：updatePhnum 写 + getHtmlData_index 回读一致才算成功，
/// 成功才回写 DB；回读失败/不一致明确失败且不回写（DB 与设备一致）。
async fn sim_apply(
    state: &AppState,
    dev: &DeviceRecord,
    sim1: Option<&str>,
    sim2: Option<&str>,
) -> Result<(), CtrlError> {
    let _guard = crate::db::device_write_lock(dev.id).lock_owned().await;
    if !same_target(state, dev) {
        return Err(CtrlError::BusinessFailed {
            code: None,
            detail: "设备身份已变化，未下发 SIM 修改，请重新选择".into(),
        });
    }
    crate::devices::verify_physical_target(state, dev).await.map_err(|e|CtrlError::Blocked(e.detail))?;
    // Device firmware writes the pair together. Read under the device lock so
    // a retained slot never comes from the list cache or another target.
    let current = if sim1.is_none() || sim2.is_none() {
        get_html_data_index(state, dev, &["SIM1_PHNUM", "SIM2_PHNUM"]).await?
    } else {
        Value::Null
    };
    let resolve = |value: Option<&str>, field: &str| -> Result<String, CtrlError> {
        if let Some(number) = value {
            return Ok(number.to_owned());
        }
        data_string_opt(&current, field)
            .filter(|n| n.is_empty() || validate_phone(n).is_ok())
            .ok_or_else(|| CtrlError::Blocked(format!("无法读取要保留的 {field}，未修改号码")))
    };
    let sim1 = resolve(sim1, "SIM1_PHNUM")?;
    let sim2 = resolve(sim2, "SIM2_PHNUM")?;
    if !same_target(state, dev) {
        return Err(CtrlError::Blocked("设备身份已变化，未修改号码".into()));
    }
    let form = format!(
        "sim1Phnum={}&sim2Phnum={}",
        pct_encode(&sim1),
        pct_encode(&sim2)
    )
    .into_bytes();
    let (status, text) = digest_req(
        state,
        dev,
        "POST",
        "/mgr?a=updatePhnum",
        Some(form),
        ctrl_timeout(state),
    )
    .await?;
    check_write_response(status, &text)?;
    let data = get_html_data_index(state, dev, &["SIM1_PHNUM", "SIM2_PHNUM"])
        .await
        .map_err(|e| {
            CtrlError::UnknownOutcome(format!(
                "SIM 已下发但回读失败，结果未确认，未回写数据库: {}",
                ctrl_error_detail(&e)
            ))
        })?;
    // v5.1.1：回读字段缺失不得验证通过（缺失 != 明确空串清空），不回写 DB。
    let (Some(read1), Some(read2)) = (
        data_string_opt(&data, "SIM1_PHNUM"),
        data_string_opt(&data, "SIM2_PHNUM"),
    ) else {
        return Err(CtrlError::UnknownOutcome(
            "SIM 写后回读缺 SIM1_PHNUM/SIM2_PHNUM 字段，结果未确认，未回写数据库".into(),
        ));
    };
    if read1 != sim1 || read2 != sim2 {
        return Err(CtrlError::UnknownOutcome(format!(
            "SIM 写后回读不一致（设备 sim1={} sim2={}），未回写数据库",
            mask_phone(&read1),
            mask_phone(&read2)
        )));
    }
    let updated = db_exec(
        state,
        "UPDATE devices SET sim1number=?2, sim2number=?3 WHERE id=?1 AND instance_id=?4 AND ip=?5 AND COALESCE(port,80)=?6 AND COALESCE(last_seen_source,'')<>'identity_conflict'",
        &[&dev.id, &sim1, &sim2, &dev.instance_id, &dev.ip, &dev.port],
    )
    .map_err(|_| CtrlError::UnknownOutcome("设备已更新但数据库回写失败，请核对".into()))?;
    if updated != 1 {
        return Err(CtrlError::UnknownOutcome(
            "回读时设备身份或地址已变化，未回写号码，请核对".into(),
        ));
    }
    let _ = state.db.touch_instance(dev, now_ts(), "probe");
    Ok(())
}

/// POST /api/devices/{id}/sim {sim1, sim2}
async fn sim_one(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = addr.0.clone();
    let id: i64 = id
        .trim()
        .parse()
        .ok()
        .filter(|v| *v > 0)
        .ok_or_else(|| ApiError::bad_request("设备 id 不合法"))?;
    let body = parse_body(&body)?;
    let (sim1, sim2) = parse_sim_fields(&body)?;
    // 原版单台 SIM 404 文案 Device not found，保持对等
    let dev = get_device_or_404(&state, id, "Device not found")?;
    verify_instance(&dev, &body)?;
    match sim_apply(&state, &dev, Some(&sim1), Some(&sim2)).await {
        Ok(()) => {
            audit(
                &state,
                "sim_set",
                Some(id),
                &ip,
                &format!(
                    "sim1={} sim2={} ok verified",
                    mask_phone(&sim1),
                    mask_phone(&sim2)
                ),
            );
            Ok(json_ok(json!({
                "ok": true, "deviceId": id, "verified": true,
                "sim1": mask_phone(&sim1), "sim2": mask_phone(&sim2)
            })))
        }
        Err(e) => {
            audit(
                &state,
                "sim_set",
                Some(id),
                &ip,
                &format!(
                    "sim1={} sim2={} failed: {}",
                    mask_phone(&sim1),
                    mask_phone(&sim2),
                    ctrl_error_detail(&e)
                ),
            );
            Err(ctrl_error_to_api(e))
        }
    }
}

/// POST /api/devices/batch/sim {device_ids, sim1, sim2, confirm:true}
/// v5.2.1（P1-1）：无 confirm 整批 400 且不向任何设备发请求。
async fn sim_batch(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = addr.0.clone();
    let body = parse_body(&body)?;
    let ids = parse_batch_ids(&body)?;
    if let Err(e) = require_confirm(&body) {
        audit(
            &state,
            "sim_batch",
            None,
            &ip,
            &format!("count={} rejected: confirm missing", ids.len()),
        );
        return Err(e);
    }
    let (sim1, sim2) = sim_changes(&body)?;
    let slots = resolve_slots(&state, &ids)?;
    verify_batch_instances(&slots, &body)?;
    for slot in &slots {
        if let Slot::Missing(id) = slot {
            audit(&state, "sim_batch", Some(*id), &ip, "failed: 设备不存在");
        }
    }
    let state2 = state.clone();
    let results = run_batch(
        slots,
        BATCH_CONCURRENCY,
        BATCH_STAGGER_MS,
        |id| {
            json!({"id": id, "ip": "", "ok": false, "verified": false,
                   "status": "failed", "error": "设备不存在"})
        },
        move |dev| {
            let state = state2.clone();
            let sim1 = sim1.clone();
            let sim2 = sim2.clone();
            let ip = ip.clone();
            async move {
                let audit_number = |n: &Option<String>| match n.as_deref() {
                    None => "keep".to_owned(),
                    Some("") => "clear".to_owned(),
                    Some(number) => mask_phone(number),
                };
                match sim_apply(&state, &dev, sim1.as_deref(), sim2.as_deref()).await {
                    Ok(()) => {
                        audit(
                            &state,
                            "sim_batch",
                            Some(dev.id),
                            &ip,
                            &format!(
                                "sim1={} sim2={} ok verified",
                                audit_number(&sim1),
                                audit_number(&sim2)
                            ),
                        );
                        json!({"id": dev.id, "ip": dev.ip, "ok": true, "verified": true, "status": "verified"})
                    }
                    Err(e) => {
                        let detail = ctrl_error_detail(&e);
                        audit(
                            &state,
                            "sim_batch",
                            Some(dev.id),
                            &ip,
                            &format!(
                                "sim1={} sim2={} failed: {detail}",
                                audit_number(&sim1),
                                audit_number(&sim2)
                            ),
                        );
                        let status = match &e {
                            CtrlError::UnknownOutcome(_) | CtrlError::Timeout => "unconfirmed",
                            _ => "failed",
                        };
                        json!({"id": dev.id, "ip": dev.ip, "ok": false, "verified": false,
                               "status": status, "error": detail})
                    }
                }
            }
        },
    )
    .await;
    Ok(batch_response(results))
}

// ---------- 5. OTA check + upgrade ----------

struct OtaInfo {
    current: String,
    new: String,
    has_update: bool,
}

/// GET /ota?a=chkNewVer。版本字段双缺失判未知（不报「已最新」，
/// 修原版空体 ok:true 假成功面）。curVer 非空回写 firmware_version。
async fn ota_check_device(
    state: &AppState,
    dev: &DeviceRecord,
    timeout: Duration,
) -> Result<OtaInfo, CtrlError> {
    if !same_target(state, dev) {
        return Err(CtrlError::BusinessFailed {
            code: None,
            detail: "设备身份或地址已变化，请重新检查".into(),
        });
    }
    crate::devices::verify_physical_target(state,dev).await.map_err(|e| {
        if e.status==StatusCode::GATEWAY_TIMEOUT { CtrlError::Timeout }
        else { CtrlError::Blocked(e.detail) }
    })?;
    let (status, text) = digest_req(state, dev, "GET", "/ota?a=chkNewVer", None, timeout).await?;
    if status != 200 {
        return Err(CtrlError::Http {
            status,
            detail: String::new(),
        });
    }
    let v =
        parse_json_body(&text).ok_or_else(|| CtrlError::Malformed("OTA 检查应答非 JSON".into()))?;
    if let Some(e) = business_failure(&v) {
        return Err(e);
    }
    crate::devices::verify_reported_identity(state,dev,&[&v]).map_err(|e|CtrlError::Blocked(e.detail))?;
    let mut current = data_string(&v, "curVer");
    let new = data_string(&v, "newVer");
    let has_flag = match v.get("hasUpdate") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(Value::String(s)) if s.eq_ignore_ascii_case("true") || s == "1" => Some(true),
        Some(Value::String(s)) if s.eq_ignore_ascii_case("false") || s == "0" => Some(false),
        Some(Value::Number(n)) if n.as_i64() == Some(1) => Some(true),
        Some(Value::Number(n)) if n.as_i64() == Some(0) => Some(false),
        _ => return Err(CtrlError::UnknownOutcome("设备返回的更新标记无法识别".into())),
    };
    current = current.trim().to_owned();
    let new = new.trim().to_owned();
    // 真机固件（X31 v135 等）的 chkNewVer 只回 hasUpdate/newVer，不带 curVer：
    // 回落到 getHtmlData_index 的 DEV_VER 取当前固件；拿不到再用库里已存的版本。
    if current.is_empty() {
        let from_info = match get_html_data_index(state, dev, &["DEV_VER"]).await {
            Ok(data) => {
                let raw = data_string(&data, "DEV_VER");
                match crate::devices::split_hw_ver(&raw) {
                    (_, Some(fw)) => Some(fw),
                    _ if !raw.is_empty() => Some(raw),
                    _ => None,
                }
            }
            Err(_) => None,
        };
        current = from_info
            .or_else(|| (!dev.firmware_version.trim().is_empty()).then(|| dev.firmware_version.trim().to_owned()))
            .unwrap_or_default();
    }
    let coherent_candidate = !new.is_empty() && ver_key(&new) != ver_key(&current);
    if current.is_empty() || (has_flag == Some(true) && !coherent_candidate) {
        return Err(CtrlError::UnknownOutcome(
            "设备返回版本信息不完整或冲突，无法确认是否有更新".into(),
        ));
    }
    let has_update = has_flag.unwrap_or(coherent_candidate);
    if !same_target(state, dev)
        || !matches!(state.db.touch_instance(dev, now_ts(), "probe"), Ok(true))
    {
        return Err(CtrlError::BusinessFailed {
            code: None,
            detail: "无法确认设备身份，请重新检查".into(),
        });
    }
    if !current.is_empty() && !matches!(db_exec(
            state,
            "UPDATE devices SET firmware_version=?2 WHERE id=?1 AND instance_id=?3 AND ip=?4 AND COALESCE(port,80)=?5 AND COALESCE(last_seen_source,'')<>'identity_conflict'",
            &[&dev.id, &current, &dev.instance_id, &dev.ip, &dev.port],
        ), Ok(1)) {
        return Err(CtrlError::UnknownOutcome("设备身份已变化或版本保存失败，请重新检查".into()));
    }
    Ok(OtaInfo {
        current,
        new,
        has_update,
    })
}

// A version-confirmed result is the only read-side evidence for clearing a pending OTA.
fn ota_pending_candidate(state: &AppState, dev: &DeviceRecord, current: &str) -> Result<Option<(String,i64)>, String> {
    let conn = state.db.lock_conn();
    let mut stmt = conn
        .prepare("SELECT candidate,created_ts FROM comm_ota_pending WHERE instance_id=?1")
        .map_err(|e| e.to_string())?;
    let rows: Vec<(String, i64)> = stmt
        .query_map([&dev.instance_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();
    drop(stmt);
    // 设备当前版本与占位候选版本按归一化比较（v166 与 166 视为同一版本）。
    let key = ver_key(current);
    let mut remaining = Vec::new();
    for (candidate, ts) in rows {
        if !current.is_empty() && ver_key(&candidate) == key {
            conn.execute(
                "DELETE FROM comm_ota_pending WHERE instance_id=?1 AND candidate=?2 AND created_ts=?3",
                rusqlite::params![dev.instance_id, candidate, ts],
            )
            .map_err(|e| e.to_string())?;
        } else {
            remaining.push((candidate, ts));
        }
    }
    Ok(remaining.into_iter().next())
}

fn ota_clear_claim(state: &AppState, dev: &DeviceRecord, candidate: &str) -> bool {
    matches!(db_exec(state,
        "DELETE FROM comm_ota_pending WHERE instance_id=?1 AND candidate=?2",
        &[&dev.instance_id, &candidate]), Ok(1))
}

fn ota_rate_gate(state: &AppState, client_ip: &str) -> ApiResult<()> {
    let key = if client_ip.is_empty() {
        "ota:unknown".to_string()
    } else {
        format!("ota:{client_ip}")
    };
    rate_gate(
        state,
        "ota",
        &key,
        OTA_RATE_LIMIT,
        "OTA 操作过于频繁，请稍后再试",
    )
}

/// POST /api/devices/batch/ota/check {device_ids}
async fn ota_check(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = addr.0.clone();
    let body = parse_body(&body)?;
    let ids = parse_batch_ids(&body)?;
    ota_rate_gate(&state, &ip)?;
    ensure_tables(&state).map_err(|_| ApiError::internal("无法读取升级状态"))?;
    let slots = resolve_slots(&state, &ids)?;
    verify_batch_instances(&slots, &body)?;
    for slot in &slots {
        if let Slot::Missing(id) = slot {
            audit(&state, "ota_check", Some(*id), &ip, "failed: 设备不存在");
        }
    }
    let state2 = state.clone();
    let results = run_batch(
        slots,
        BATCH_CONCURRENCY,
        BATCH_STAGGER_MS,
        |id| {
            json!({"id": id, "ip": "", "ok": false, "status": "error", "error": "设备不存在",
                     "check_status": "error", "upgrade_status": "not_started",
                     "readback_status": "not_started", "upgrade_triggered": false})
        },
        move |dev| {
            let state = state2.clone();
            let ip = ip.clone();
            async move {
                let _guard = crate::db::device_write_lock(dev.id).lock_owned().await;
                match ota_check_device(&state, &dev, ctrl_timeout(&state)).await {
                    Ok(info) => {
                        match ota_pending_candidate(&state, &dev, &info.current) {
                            Ok(Some((candidate,claim_ts))) => return json!({
                                "id": dev.id, "ip": dev.ip, "instance_id": dev.instance_id,
                                "ok":false, "hasUpdate":false, "status":"pending", "pending":true,
                                "currentVer":info.current, "newVer":candidate, "pending_claim":claim_ts.to_string(),
                                "error":"此前升级结果尚未确认，已阻止重复升级；请核实设备版本",
                                "check_status":"ok","upgrade_status":"unknown","readback_status":"pending",
                                "upgrade_triggered":false,"upgrade_may_have_triggered":true
                            }),
                            Err(_) => return json!({"id":dev.id,"ip":dev.ip,"ok":false,"status":"error",
                                "error":"无法读取升级状态，请检查数据库"}),
                            Ok(None) => {}
                        }
                        audit(
                            &state,
                            "ota_check",
                            Some(dev.id),
                            &ip,
                            &format!(
                                "current={} new={} hasUpdate={}",
                                info.current, info.new, info.has_update
                            ),
                        );
                        json!({
                            "id": dev.id, "ip": dev.ip, "ok": true,
                            "instance_id": dev.instance_id,
                            "hasUpdate": info.has_update,
                            "currentVer": info.current, "newVer": info.new,
                            "status": if info.has_update { "update_available" } else { "latest" },
                            // v5.1.1（09）：check/upgrade/readback 状态分开，纯检查不产生已触发语义。
                            "check_status": "ok", "upgrade_status": "not_started",
                            "readback_status": "not_started", "upgrade_triggered": false
                        })
                    }
                    Err(e) => {
                        let detail = ctrl_error_detail(&e);
                        let check_status = match &e {
                            CtrlError::Timeout => "timeout",
                            CtrlError::UnknownOutcome(_) => "unknown",
                            _ => "error",
                        };
                        let status = match e {
                            CtrlError::Timeout | CtrlError::UnknownOutcome(_) => "unknown",
                            _ => "error",
                        };
                        audit(
                            &state,
                            "ota_check",
                            Some(dev.id),
                            &ip,
                            &format!("failed: {detail}"),
                        );
                        json!({
                            "id": dev.id, "ip": dev.ip, "ok": false,
                            "status": status, "error": detail,
                            "check_status": check_status, "upgrade_status": "not_started",
                            "readback_status": "not_started", "upgrade_triggered": false
                        })
                    }
                }
            }
        },
    )
    .await;
    Ok(batch_response(results))
}

/// OTA 单台升级：预检 -> updOtaOnline -> 版本回读轮询。
/// 超时/断连/回读未达新版本一律 status=unknown|pending（ok:false，
/// pending:true），不假成功也不假失败——设备可能正在重启升级。
async fn ota_upgrade_one(
    state: Arc<AppState>,
    dev: DeviceRecord,
    client_ip: String,
    expected: Option<String>,
) -> Value {
    let finish = |mut v: Value, audit_detail: String| {
        if let Some(obj) = v.as_object_mut() {
            obj.insert("id".into(), json!(dev.id));
            obj.insert("ip".into(), json!(dev.ip));
        }
        audit(
            &state,
            "ota_upgrade",
            Some(dev.id),
            &client_ip,
            &audit_detail,
        );
        v
    };
    // Hold the same lock used by scan/delete through preflight, trigger and readback.
    let _guard = crate::db::device_write_lock(dev.id).lock_owned().await;
    let info = match ota_check_device(&state, &dev, ctrl_timeout(&state)).await {
        Ok(info) => info,
        Err(e) => {
            let detail = ctrl_error_detail(&e);
            let check_status = match &e {
                CtrlError::Timeout => "timeout",
                CtrlError::UnknownOutcome(_) => "unknown",
                _ => "error",
            };
            let status = match e {
                CtrlError::Timeout | CtrlError::UnknownOutcome(_) => "unknown",
                _ => "error",
            };
            // v5.1.1（09）：预检失败/超时不等于升级已触发，pending=false。
            return finish(
                json!({"ok": false, "status": status, "pending": false, "error": detail,
                       "check_status": check_status, "upgrade_status": "not_started",
                       "readback_status": "not_started", "upgrade_triggered": false}),
                format!("precheck failed: {detail}"),
            );
        }
    };
    match ota_pending_candidate(&state, &dev, &info.current) {
        Ok(Some((candidate,_))) => return finish(
            json!({"ok":false,"status":"pending","pending":true,"currentVer":info.current,
                "newVer":candidate,"error":"此前升级结果尚未确认，已阻止重复下发",
                "check_status":"ok","upgrade_status":"unknown","readback_status":"pending",
                "upgrade_triggered":false,"upgrade_may_have_triggered":true}),
            "previous upgrade unresolved; duplicate blocked".into()),
        Err(_) => return finish(
            json!({"ok":false,"status":"error","pending":false,"error":"无法读取升级状态，未触发升级"}),
            "upgrade ledger read failed".into()),
        Ok(None) => {}
    }
    if expected.as_ref().is_some_and(|v| v != &info.new) {
        return finish(
            json!({"ok": false, "status": "error", "pending": false,
                   "currentVer": info.current, "newVer": info.new,
                   "error": "目标固件版本已变化，未触发升级，请重新检查并确认",
                   "check_status": "changed", "upgrade_status": "not_started",
                   "readback_status": "not_started", "upgrade_triggered": false}),
            "target version changed; upgrade cancelled".into(),
        );
    }
    if !info.has_update || info.new.is_empty() || ver_key(&info.new) == ver_key(&info.current) {
        return finish(
            json!({
                "ok": false, "status": "latest", "pending": false,
                "currentVer": info.current, "newVer": info.new,
                "error": "已是最新版本",
                "check_status": "ok", "upgrade_status": "not_started",
                "readback_status": "not_started", "upgrade_triggered": false
            }),
            format!("latest current={}", info.current),
        );
    }
    // Nanosecond timestamp distinguishes successive claims for the same candidate.
    // Serialize as text on JSON interfaces to avoid JS integer rounding.
    let claim_ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .ok().and_then(|d| i64::try_from(d.as_nanos()).ok()).unwrap_or(0);
    if claim_ts == 0 || !matches!(db_exec(&state,
        "INSERT INTO comm_ota_pending(instance_id,device_id,candidate,created_ts) VALUES(?1,?2,?3,?4)",
        &[&dev.instance_id,&dev.id,&info.new,&claim_ts]), Ok(1)) {
        return finish(json!({"ok":false,"status":"error","pending":false,
            "error":"无法保存升级占位，未触发升级"}), "upgrade ledger claim failed".into());
    }
    let trigger_ack = match digest_req(
        &state,
        &dev,
        "GET",
        "/ota?a=updOtaOnline",
        None,
        ctrl_timeout(&state),
    )
    .await
    {
        Ok((status, _)) if status != 200 && !matches!(status, 401 | 403 | 404) => {
            return finish(
                json!({"ok":false, "status":"unknown", "pending":true,
                    "currentVer":info.current, "newVer":info.new,
                    "error":"设备返回服务错误，升级是否已触发未确认，请重新检查版本，勿重复升级",
                    "check_status":"ok", "upgrade_status":"unknown",
                    "readback_status":"not_started", "upgrade_triggered":false,
                    "upgrade_may_have_triggered":true}),
                format!("upgrade response unconfirmed: HTTP {status}"),
            );
        }
        Ok((status, text)) => {
            if let Err(e) = check_write_response(status, &text) {
                let detail = ctrl_error_detail(&e);
                if !ota_clear_claim(&state, &dev, &info.new) {
                    return finish(json!({"ok":false,"status":"pending","pending":true,
                        "error":"升级拒绝但无法清除占位，请检查数据库"}), "upgrade ledger cleanup failed".into());
                }
                return finish(
                    json!({
                        "ok": false, "status": "error", "pending": false,
                        "currentVer": info.current, "newVer": info.new,
                        "error": detail,
                        "check_status": "ok", "upgrade_status": "rejected",
                        "readback_status": "not_started", "upgrade_triggered": false
                    }),
                    format!(
                        "upgrade rejected current={} new={}: {detail}",
                        info.current, info.new
                    ),
                );
            }
            parse_json_body(&text).is_some_and(|v| {
                v.get("success") == Some(&Value::Bool(true))
                    || v.get("code").and_then(Value::as_i64) == Some(0)
            })
        }
        Err(e @ (CtrlError::Timeout | CtrlError::Connect(_) | CtrlError::UnknownOutcome(_) | CtrlError::Malformed(_))) => {
            let detail = ctrl_error_detail(&e);
            return finish(
                json!({
                    "ok": false, "status": "unknown", "pending": true,
                    "currentVer": info.current, "newVer": info.new,
                    "error": "升级请求未确认，设备可能正在重启升级，请稍后重新检查版本，勿重复升级",
                    "check_status": "ok", "upgrade_status": "unknown",
                    "readback_status": "not_started", "upgrade_triggered": false,
                    "upgrade_may_have_triggered": true
                }),
                format!(
                    "upgrade unknown current={} new={}: {detail}",
                    info.current, info.new
                ),
            );
        }
        Err(e) => {
            let detail = ctrl_error_detail(&e);
            if !ota_clear_claim(&state, &dev, &info.new) {
                return finish(json!({"ok":false,"status":"pending","pending":true,
                    "error":"无法清除升级占位，请检查数据库"}), "upgrade ledger cleanup failed".into());
            }
            return finish(
                json!({
                    "ok": false, "status": "error", "pending": false,
                    "currentVer": info.current, "newVer": info.new,
                    "error": detail,
                    "check_status": "ok", "upgrade_status": "error",
                        "readback_status": "not_started", "upgrade_triggered": false
                }),
                format!(
                    "upgrade failed current={} new={}: {detail}",
                    info.current, info.new
                ),
            );
        }
    };
    // 升级后版本回读：短超时轮询 3 次（设备重启窗口内不可达属正常）
    let poll_timeout = ctrl_timeout(&state).min(Duration::from_secs(2));
    let mut last_current = info.current.clone();
    for attempt in 0..3 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        if let Ok(after) = ota_check_device(&state, &dev, poll_timeout).await {
            last_current = after.current.clone();
            if ver_key(&after.current) == ver_key(&info.new) {
                if !ota_clear_claim(&state, &dev, &info.new) {
                    return finish(json!({"ok":false,"status":"pending","pending":true,
                        "currentVer":after.current,"newVer": info.new,
                        "error":"版本已确认但升级状态保存失败，请重新检查"}), "upgrade ledger cleanup failed".into());
                }
                return finish(
                    json!({
                        "ok": true, "status": "upgraded", "pending": false,
                        "verified": true,
                        "currentVer": after.current, "newVer": info.new,
                        "check_status": "ok", "upgrade_status": "triggered",
                        "readback_status": "verified", "upgrade_triggered": true
                    }),
                    format!("upgraded {} -> {} verified", info.current, info.new),
                );
            }
        }
    }
    finish(
        json!({
            "ok": false, "status": if trigger_ack { "pending" } else { "unknown" }, "pending": true,
            "verified": false,
            "currentVer": last_current, "newVer": info.new,
            "error": if trigger_ack { "设备明确受理但版本回读未确认，请稍后重新检查版本" }
                else { "设备应答未明确受理且版本回读未确认，勿重复升级" },
            "check_status": "ok", "upgrade_status": if trigger_ack { "triggered" } else { "unknown" },
            "readback_status": "pending", "upgrade_triggered": trigger_ack,
            "upgrade_may_have_triggered": !trigger_ack
        }),
        format!(
            "upgrade pending current={} new={} last_read={}",
            info.current, info.new, last_current
        ),
    )
}

/// Clear only an explicitly inspected, still-current unresolved claim after
/// the operator confirms independently that the device is no longer upgrading.
/// Never dispatch a firmware command here; a new check+confirmation is required.
async fn ota_resolve(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_body(&body)?;
    require_confirm(&body)?;
    let id = parse_device_id(&body)?;
    let expected_instance = body.get("expected_instance_id").and_then(Value::as_str)
        .filter(|s| !s.is_empty()).ok_or_else(|| ApiError::bad_request("缺少设备身份"))?;
    let candidate = body.get("expected_candidate").and_then(Value::as_str)
        .filter(|s| !s.is_empty()).ok_or_else(|| ApiError::bad_request("缺少待确认版本"))?;
    let current = body.get("expected_current").and_then(Value::as_str)
        .filter(|s| !s.is_empty() && *s != candidate).ok_or_else(|| ApiError::bad_request("缺少当前版本"))?;
    let claim_ts = body.get("pending_claim").and_then(Value::as_str)
        .and_then(|s| s.parse::<i64>().ok()).filter(|n| *n > 0)
        .ok_or_else(|| ApiError::bad_request("缺少升级占位标识"))?;
    ota_rate_gate(&state, &addr.0)?;
    ensure_tables(&state).map_err(|_|ApiError::internal("无法读取升级状态"))?;
    let _guard = crate::db::device_write_lock(id).lock_owned().await;
    let dev = get_device_or_404(&state, id, "设备不存在")?;
    if dev.instance_id != expected_instance {
        return Err(ApiError::new(StatusCode::CONFLICT,"设备身份已变化，请重新检查"));
    }
    let info = ota_check_device(&state, &dev, ctrl_timeout(&state)).await
        .map_err(|_| ApiError::new(StatusCode::CONFLICT,"无法确认设备当前版本，未清除升级占位"))?;
    if info.current != current {
        return Err(ApiError::new(StatusCode::CONFLICT,"当前版本已变化，请重新检查"));
    }
    if !matches!(db_exec(&state,
        "DELETE FROM comm_ota_pending WHERE instance_id=?1 AND candidate=?2 AND created_ts=?3",
        &[&dev.instance_id,&candidate,&claim_ts]), Ok(1)) {
        return Err(ApiError::new(StatusCode::CONFLICT,"升级占位已变化或保存失败，请重新检查"));
    }
    audit(&state,"ota_resolve",Some(id),&addr.0,&format!("operator confirmed unresolved upgrade; current={current} candidate={candidate}; no firmware command"));
    Ok(json_ok(json!({"ok":true,"status":"resolved","deviceId":id})))
}

/// POST /api/devices/batch/ota/upgrade {device_ids, confirm:true}
/// 无 confirm 整批 400 且不向设备发任何请求。
async fn ota_upgrade(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = addr.0.clone();
    let body = parse_body(&body)?;
    let ids = parse_batch_ids(&body)?;
    if body.get("confirm") != Some(&Value::Bool(true)) {
        audit(
            &state,
            "ota_upgrade",
            None,
            &ip,
            &format!("count={} rejected: confirm missing", ids.len()),
        );
        return Err(ApiError::bad_request(
            "OTA 升级需要确认后才能执行（confirm:true）",
        ));
    }
    // Older clients omit the map. If supplied, require the entire confirmed set.
    let versions = body.get("expected_versions").cloned();
    if let Some(map) = &versions {
        if map.as_object().map(|m| m.len()) != Some(ids.len())
            || ids.iter().any(|id| {
                !map.get(id.to_string())
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
            })
        {
            return Err(ApiError::bad_request("请重新检查每台设备的目标固件版本"));
        }
    }
    ota_rate_gate(&state, &ip)?;
    ensure_tables(&state).map_err(|_| ApiError::internal("无法读取升级状态"))?;
    let slots = resolve_slots(&state, &ids)?;
    verify_batch_instances(&slots, &body)?;
    for slot in &slots {
        if let Slot::Missing(id) = slot {
            audit(&state, "ota_upgrade", Some(*id), &ip, "failed: 设备不存在");
        }
    }
    let state2 = state.clone();
    let results = run_batch(
        slots,
        OTA_UPGRADE_CONCURRENCY,
        OTA_UPGRADE_STAGGER_MS,
        |id| {
            json!({"id": id, "ip": "", "ok": false, "status": "error", "pending": false, "error": "设备不存在",
                   "check_status": "error", "upgrade_status": "not_started",
                   "readback_status": "not_started", "upgrade_triggered": false})
        },
        move |dev| {
            let expected = versions
                .as_ref()
                .and_then(|map| map.get(dev.id.to_string()))
                .and_then(Value::as_str)
                .map(str::to_owned);
            ota_upgrade_one(state2.clone(), dev, ip.clone(), expected)
        },
    )
    .await;
    Ok(batch_response(results))
}
