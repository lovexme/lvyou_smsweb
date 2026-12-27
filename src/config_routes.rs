//! 阶段2 C路：批量配置（读/正则预览/写/预设）+ 转发（基础/增强）。
//!
//! 原版对照：`backend/routes/config.py`（批量配置五端点）、
//! `backend/routes/devices.py:613-683`（batch/forward、batch/enhanced-forward）、
//! `backend/device_client.py:116-163`（PROPF 读 / updateProf 写）。
//! 路径与请求字段对齐原版；刻意偏离（安全修复，逐项标注）：
//! 1. 配置读默认打码（原版全文含密钥返回浏览器）；`reveal:true` 必须同时
//!    `confirm:true` 并记审计 `config_read_reveal`（原版无此概念）。
//! 2. 预览生成 `preview_id` 快照绑定（设备集+pattern/replacement/flags 或
//!    preset+逐台原/替换后配置哈希，TTL 600s，一次性消费）；写入必须带
//!    preview_id 且与快照一致，确认集=执行集（修原版 F-19 mode 残留 /
//!    F-22 确认集≠执行集）。原版可无预览直接写，此处拒绝（400/409）。
//! 3. 写前原配置快照落库 `config_snapshots`（可恢复）；写后回读与预期
//!    不一致自动回滚，且回滚结果必检（修 F-19 回滚不检查）：回滚失败
//!    明确报「需人工处理」+ 快照 id，绝不假成功。
//!    快照含配置密钥：与 `devices.passwd` 同级，明文存 DB、靠 DB 文件
//!    0600 兜底（db.rs 收紧），API 永不回显快照内容；加密落库待定，
//!    不得假装已加密。预览快照只存哈希，不存配置原文。
//! 4. 缺失 device_id 显式逐台失败（修 F-11 静默消失），去重保序；
//!    批量上限统一 64（配置与原版一致；转发原版 128，此处按阶段2
//!    约束收紧为 64）。
//! 5. 转发 method 白名单 + URL 校验（原版无校验）：method 仅原版已知集
//!    {0,1,2,8,10,11,13,16,21,22,30,35,90,99}，未知 method 原版落
//!    else 分支下发 forwardUrl/notifyUrl，此处 400 拒绝；URL 字段非空时
//!    须 http/https、含 host、无 userinfo、无空白/控制字符、≤2048。
//!    SSRF 说明：转发 URL 由设备侧请求（非本服务出站），且转发到内网
//!    服务器是合法用途，故不做私网拦截；本服务出站到设备的地址仍过
//!    ctrl::validate_base 白名单。审计只记 method/台数/URL host，
//!    不记 path/query（常含 token）与任何密钥字段。
//! 6. enhanced-forward：原版前端零入口（frontend/src 全仓无
//!    batch/forward / enhanced-forward 调用，2026-12-14 grep 核对），
//!    属死代码面；但字段映射表成本低，此处完整实现全部 method 分支
//!    与 32 字段，与原版对等（仅叠加上述校验/审计/上限偏离）。
//! 7. Digest challenge realm 强制 `asyncesp` 才回送凭据（原版配置路径
//!    不探测、httpx 对任意 realm 回送）；防把设备密码发给冒充设备。
//! 8. 设备 HTTP 200 但应答 JSON 明确 success=false / code!=0 时判失败
//!    （修 F-02 只看 200）；应答为空/非 JSON 仍按原版以 200 为准
//!    （saveForwardConfig/updateProf 成功应答形态未真机验证，不猜）。
//! 9. 批量正则同时计算原文候选与脱敏候选，以脱敏候选展示并检查其与
//!    原文候选实际脱敏结果完全一致，敏感值变动和有歧义的 JSON 在预览即拒绝。
//!    写入前锁内复核原文与实际候选哈希，无快照不得写；旧脱敏哈希需重新预览。
//!
//! v5.2.1 A路：配置预览逐台绑身份（instance/dev_id/mac/ip）整批
//! 核对 409 零写入（P0-1）；增强转发强制 preview_id、普通转发
//! 强制 confirm:true（P1-1）；逐台锁内复核身份（P1-2，共享锁
//! db::device_write_lock）；转发回读字段精确值+基线差异（P1-3）；
//! 回滚冲突不覆盖（P1-5）；批量 panic 带回 id/ip（P1-8）。
//!
//! 鉴权/CSRF 由 lib.rs 全局中间件覆盖（未登录 401、cookie 写需 CSRF）。
//! 批量语义：HTTP 200 + 逐台 results/configs/previews（原版一致），
//! 单台失败不拖垮整批；请求级错误真实状态码 + {detail}。

use crate::ctrl::{digest_authorization, parse_digest_challenge, pct_encode, CtrlError};
use crate::db::now_ts;
use crate::device_routes::ClientIp;
use crate::devices::{redact_sensitive_text, DeviceRecord};
use crate::error::{ApiError, ApiResult};
use crate::platform::{rate_check_and_add, record_audit};
use crate::regex_shim;
use crate::AppState;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Map, Value};
use sha2::{Digest as _, Sha256};
use std::collections::HashSet;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// 批量上限（配置原版借 OTA_BATCH_MAX=64；转发原版 128，阶段2统一 64）。
pub const BATCH_MAX: usize = 64;
const BATCH_CONCURRENCY: usize = 4;
const PREVIEW_TTL_SECS: i64 = 600;
const PREVIEW_RATE_LIMIT: i64 = 30;
const PREVIEW_RATE_PERIOD_SECS: i64 = 60;
const SEPARATOR: &str = "~~--==~~--==";
const MAX_FIELD_CHARS: usize = 2048;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/config/backups/list", post(backup_list))
        .route("/api/config/backups/create", post(backup_create))
        .route("/api/config/backups/compare", post(backup_compare))
        .route("/api/config/backups/restore", post(backup_restore))
        .route("/api/devices/batch/config/read", post(config_read))
        .route("/api/devices/batch/config/preview", post(config_preview))
        .route("/api/devices/batch/config/write", post(config_write))
        .route(
            "/api/devices/batch/config/preset/preview",
            post(config_preset_preview),
        )
        .route(
            "/api/devices/batch/config/preset/write",
            post(config_preset_write),
        )
        .route("/api/devices/batch/forward", post(batch_forward))
        .route(
            "/api/devices/batch/enhanced-forward",
            post(batch_enhanced_forward),
        )
        .route(
            "/api/devices/batch/enhanced-forward/preview",
            post(enhanced_forward_preview),
        )
}

// ---------- 通用 helper ----------

fn json_ok(body: Value) -> Response {
    (StatusCode::OK, Json(body)).into_response()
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

fn raw_preview_hash(s: &str) -> String {
    format!("raw-v1:{}", sha256_hex(s))
}

fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn parse_device_ids(body: &Value, over_msg: &str) -> ApiResult<Vec<i64>> {
    let arr = body
        .get("device_ids")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ApiError::bad_request("device_ids required"))?;
    if arr.is_empty() {
        return Err(ApiError::bad_request("device_ids required"));
    }
    if arr.len() > BATCH_MAX {
        return Err(ApiError::bad_request(over_msg.to_string()));
    }
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for v in arr {
        let id = v
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or_else(|| ApiError::bad_request("请求体格式错误"))?;
        if seen.insert(id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

fn opt_string(body: &Value, key: &str) -> ApiResult<String> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(ApiError::bad_request("请求体格式错误")),
    }
}

enum Target {
    Found(Box<DeviceRecord>),
    Missing(i64),
}

fn load_targets(state: &AppState, ids: &[i64]) -> ApiResult<Vec<Target>> {
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        match state.db.get_device(*id) {
            Ok(Some(d)) => out.push(Target::Found(Box::new(d))),
            Ok(None) => out.push(Target::Missing(*id)),
            Err(_) => return Err(ApiError::internal("服务器内部错误")),
        }
    }
    Ok(out)
}

/// Browser operations carry the identity saved at selection time. Legacy
/// read/preview-only callers may omit it; direct write operations may not.
fn expected_instances<'a>(
    body: &'a Value,
    ids: &[i64],
    required: bool,
) -> ApiResult<Option<&'a Map<String, Value>>> {
    let Some(value) = body.get("expected_instances") else {
        if required {
            return Err(ApiError::bad_request("expected_instances required"));
        }
        return Ok(None);
    };
    let expected = value.as_object().ok_or_else(|| ApiError::bad_request("expected_instances required"))?;
    if expected.len() != ids.len() || ids.iter().any(|id| {
        expected.get(&id.to_string()).and_then(Value::as_str)
            .is_none_or(|v| v.trim().is_empty())
    }) {
        return Err(ApiError::bad_request("expected_instances must cover exactly device_ids"));
    }
    Ok(Some(expected))
}

fn verify_selection(targets: &[Target], expected: Option<&Map<String, Value>>) -> ApiResult<()> {
    if let Some(expected) = expected {
        if targets.iter().any(|t| match t {
            Target::Found(dev) => expected.get(&dev.id.to_string()).and_then(Value::as_str)
                != Some(dev.instance_id.as_str()) || !confirmed_device(dev),
            Target::Missing(_) => false, // missing remains an explicit per-device result
        }) {
            return Err(ApiError::new(StatusCode::CONFLICT, "设备身份已变化，请重新选择设备"));
        }
    }
    Ok(())
}

fn missing_result(id: i64) -> Value {
    json!({"id": id, "ip": "", "ok": false, "error": "设备不存在"})
}

async fn run_batch<F, Fut>(targets: Vec<Target>, f: F) -> Vec<Value>
where
    F: Fn(Target) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Value> + Send + 'static,
{
    let sem = Arc::new(tokio::sync::Semaphore::new(BATCH_CONCURRENCY));
    let f = Arc::new(f);
    let mut handles = Vec::with_capacity(targets.len());
    for t in targets {
        // v5.2.1 P1-8：spawn 前捕获 id/ip，任务 panic 兜底带回
        // 真实 id/ip（旧版 id=0 丢台，无法定位哪台异常）。
        let (tid, tip) = match &t {
            Target::Found(dev) => (dev.id, dev.ip.clone()),
            Target::Missing(id) => (*id, String::new()),
        };
        let sem = sem.clone();
        let f = f.clone();
        handles.push((
            tid,
            tip,
            tokio::spawn(async move {
                let _permit = sem.acquire_owned().await;
                f(t).await
            }),
        ));
    }
    let mut out = Vec::with_capacity(handles.len());
    for (tid, tip, h) in handles {
        out.push(match h.await {
            Ok(v) => v,
            Err(_) => json!({"id": tid, "ip": tip, "ok": false, "error": "批量任务异常"}),
        });
    }
    out
}

fn audit(state: &AppState, action: &str, device_id: Option<i64>, ip: &str, detail: &str) {
    record_audit(state, action, device_id, ip, &redact_sensitive_text(detail));
}

// ---------- per-device 串行锁（v5.2.1 P1-2 共享注册表） ----------

/// 配置写入/转发按设备串行：同一设备的身份复核-读-写-核验-回滚
/// 全程持锁；扫描落库/删除（scan_routes）共用 db::device_write_lock
/// 同一注册表，身份轮换/删除与写入互斥。不同设备仍可并发。
fn device_write_lock(device_id: i64) -> Arc<tokio::sync::Mutex<()>> {
    crate::db::device_write_lock(device_id)
}

// ---------- 模块内建表（幂等） ----------

fn ensure_tables(state: &AppState) -> ApiResult<()> {
    let conn = state.db.lock_conn();
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS config_previews (
             preview_id TEXT PRIMARY KEY,
             created_ts INTEGER NOT NULL,
             expires_ts INTEGER NOT NULL,
             kind TEXT NOT NULL,
             device_ids TEXT NOT NULL,
             pattern TEXT NOT NULL DEFAULT '',
             replacement TEXT NOT NULL DEFAULT '',
             flags TEXT NOT NULL DEFAULT '',
             preset TEXT NOT NULL DEFAULT '',
             binding_hash TEXT NOT NULL,
             items TEXT NOT NULL,
             consumed INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS config_snapshots (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             ts INTEGER NOT NULL,
             preview_id TEXT NOT NULL DEFAULT '',
             device_id INTEGER NOT NULL,
             ip TEXT NOT NULL DEFAULT '',
             original_config TEXT NOT NULL,
             original_hash TEXT NOT NULL,
             replaced_hash TEXT NOT NULL DEFAULT '',
             status TEXT NOT NULL DEFAULT 'pending'
         );
         CREATE INDEX IF NOT EXISTS idx_config_snapshots_device
             ON config_snapshots(device_id, ts);
         CREATE TABLE IF NOT EXISTS enhanced_forward_previews (
             preview_id TEXT PRIMARY KEY,
             created_ts INTEGER NOT NULL,
             expires_ts INTEGER NOT NULL,
             method TEXT NOT NULL,
             device_ids TEXT NOT NULL,
             identities TEXT NOT NULL,
             payload_hash TEXT NOT NULL,
             consumed INTEGER NOT NULL DEFAULT 0
         );",
    )
    .map_err(|_| ApiError::internal("服务器内部错误"))?;
    // Legacy snapshots have no durable identity proof. Keep them visible, never bind
    // them to the device that happens to have the same id today.
    let has_binding: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('config_snapshots') WHERE name='binding')",
        [], |r| r.get(0)
    ).map_err(|_| ApiError::internal("检查备份结构失败"))?;
    if !has_binding {
        conn.execute("ALTER TABLE config_snapshots ADD COLUMN binding TEXT NOT NULL DEFAULT ''", [])
            .map_err(|_| ApiError::internal("升级备份结构失败"))?;
    }
    let _ = conn.execute(
        "DELETE FROM config_previews WHERE expires_ts < ?1",
        rusqlite::params![now_ts()],
    );
    Ok(())
}

// ---------- 配置打码 ----------

/// 配置主 JSON 敏感键判定（比 devices::redact_value 更宽：配置里
/// 密钥键名未知、未真机验证，宁可过打码，reveal 通道兜底）。
/// `wps` 为原版写入保护必填键，推测 WiFi 密码类标量，一并打码。
fn is_config_secret_key(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase().replace(['_', '-'], "");
    if k == "wps" || k == "key" {
        return true;
    }
    [
        "pwd",
        "passwd",
        "password",
        "token",
        "secret",
        "apikey",
        "api_key",
        "signkey",
        "sendkey",
        "devicekey",
        "auth",
        "credential",
        "private",
    ]
    .iter()
    .any(|s| k.contains(s))
        || key.trim().to_ascii_lowercase().ends_with("_key")
}

/// url/webhook 类键名判定：不整值替换为 `***`（保留结构便于排查/编辑），
/// 而是对值中的 userinfo 与敏感查询参数（token=/key=/password=/secret= 等）打码。
fn is_config_url_key(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    k.contains("url") || k.contains("webhook")
}

fn is_config_secret_query_key(raw: &str) -> bool {
    // Query names can be percent-encoded on the wire. Both masking and the
    // hidden-value write guard must recognize the identical decoded name.
    is_config_secret_key(&crate::ctrl::pct_decode(raw))
}

/// url/webhook 值脱敏：复用 `redact_sensitive_text` 打码 query 参数与 Bearer，
/// 同时遮蔽 URL userinfo 及 `bot_token=`/`signKey=` 等复合敏感查询参数。
fn redact_url_value(s: &str) -> String {
    let mut out = redact_sensitive_text(s);
    if let Some(scheme_pos) = out.find("://") {
        let auth_start = scheme_pos + 3;
        let rest = &out[auth_start..];
        let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        if let Some(at_rel) = rest[..auth_end].rfind('@') {
            let at_abs = auth_start + at_rel;
            out.replace_range(auth_start..at_abs, "***");
        }
    }
    if let Some(q_pos) = out.find('?') {
        let after_q = &out[q_pos + 1..];
        let (query, frag) = match after_q.find('#') {
            Some(f) => (&after_q[..f], &after_q[f..]),
            None => (after_q, ""),
        };
        let masked_query: String = query
            .split('&')
            .map(|pair| match pair.split_once('=') {
                Some((k, v)) if !v.is_empty() && is_config_secret_query_key(k) => {
                    format!("{k}=***")
                }
                _ => pair.to_string(),
            })
            .collect::<Vec<_>>()
            .join("&");
        out = format!("{}?{masked_query}{frag}", &out[..q_pos]);
    }
    out
}

fn redact_json_value(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(redact_sensitive_text(s)),
        Value::Array(items) => Value::Array(items.iter().map(redact_json_value).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, val)| {
                    if is_config_secret_key(k) && !val.is_object() && !val.is_array() {
                        (k.clone(), Value::String("***".to_string()))
                    } else if is_config_url_key(k) {
                        match val {
                            Value::String(s) => (k.clone(), Value::String(redact_url_value(s))),
                            _ => (k.clone(), redact_json_value(val)),
                        }
                    } else {
                        (k.clone(), redact_json_value(val))
                    }
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// 配置全文打码：主段 JSON 递归打码（单行紧凑 JSON 保持紧凑形态、多行 JSON
/// 保持 pretty 排版，响应带 redacted:true）；非 JSON 段与模板段做文本脱敏。
fn redact_config(text: &str) -> String {
    if config_main_json(text).is_none() { return "***".to_string(); }
    let (main, rest) = match text.split_once(SEPARATOR) {
        Some((m, r)) => (m, Some(r)),
        None => (text, None),
    };
    let main_trimmed = main.trim();
    let main_redacted = match serde_json::from_str::<Value>(main_trimmed) {
        Ok(v) if v.is_object() => {
            let redacted = redact_json_value(&v);
            let serialized = if main_trimmed.contains('\n') {
                serde_json::to_string_pretty(&redacted)
            } else {
                serde_json::to_string(&redacted)
            };
            serialized.unwrap_or_else(|_| "***".into())
        }
        _ => return "***".to_string(),
    };
    match rest {
        Some(r) => format!("{main_redacted}\n{SEPARATOR}{}", redact_sensitive_text(r)),
        None => main_redacted,
    }
}

// ---------- 设备 HTTP（Digest，复用 ctrl pub 函数） ----------

fn http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        // 禁止降级为 reqwest::Client::new()（会重新启用重定向并继承环境代理，破坏 SSRF 边界）；
        // 构造失败时直接 fail-fast 报错。
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(3))
            .build()
            .expect("构造 HTTP 客户端失败")
    })
}

struct DevError {
    msg: String,
    physical_error: bool,
    post_dispatch_identity_error: bool,
}

impl DevError {
    fn new(msg: impl Into<String>) -> Self {
        DevError { msg: msg.into(), physical_error: false, post_dispatch_identity_error: false }
    }
    fn physical(error: ApiError) -> Self {
        Self { msg: error.detail, physical_error: true, post_dispatch_identity_error: false }
    }
    fn post_dispatch_identity(error: ApiError) -> Self {
        Self { msg: error.detail, physical_error: false, post_dispatch_identity_error: true }
    }
}

fn form_encode(s: &str) -> String {
    pct_encode(s).replace("%20", "+")
}

fn form_body(pairs: &[(String, String)]) -> Vec<u8> {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
        .into_bytes()
}

async fn send_once(
    url: &str,
    method: &str,
    body: Option<&[u8]>,
    auth: Option<&str>,
    timeout: Duration,
) -> Result<(u16, Vec<String>, String), DevError> {
    let mut req = match method {
        "POST" => http_client().post(url),
        _ => http_client().get(url),
    }
    .timeout(timeout);
    if let Some(b) = body {
        req = req
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(b.to_vec());
    }
    if let Some(a) = auth {
        req = req.header(reqwest::header::AUTHORIZATION, a);
    }
    let mut resp = req.send().await.map_err(|e| {
        if e.is_timeout() {
            DevError::new("设备响应超时")
        } else if e.is_connect() {
            DevError::new("无法连接设备，请确认设备在线且 IP 正确")
        } else {
            DevError::new("设备通信失败，结果未知")
        }
    })?;
    let status = resp.status().as_u16();
    let challenges: Vec<String> = resp
        .headers()
        .get_all(reqwest::header::WWW_AUTHENTICATE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(|s| s.to_string()))
        .collect();
    // 流式有界读（上限 2MiB）：先判 Content-Length，再逐块累加，超限立即中断不继续读。
    const MAX_RESP_BYTES: usize = 2 * 1024 * 1024;
    if let Some(len) = resp.content_length() {
        if len > MAX_RESP_BYTES as u64 {
            return Err(DevError::new("设备应答过大"));
        }
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| DevError::new("设备通信失败，结果未知"))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_RESP_BYTES {
            return Err(DevError::new("设备应答过大"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((
        status,
        challenges,
        String::from_utf8_lossy(&bytes).into_owned(),
    ))
}

/// Digest 请求：无认证 → 401 challenge（realm 必须 asyncesp）→ 带认证
/// 重发；stale=true 再多一次；第二次 401 认证失败，不循环、不预emptive。
async fn digest_request(
    state: &AppState,
    dev: &DeviceRecord,
    method: &str,
    uri: &str,
    body: Option<Vec<u8>>,
    extra_timeout_secs: u64,
) -> Result<(u16, String), DevError> {
    let target = dev.to_target();
    let base = state
        .ctrl
        .validate_base(&target.base_url)
        .map_err(|e| match e {
            CtrlError::Blocked(d) => DevError::new(d),
            other => DevError::new(other.to_string()),
        })?;
    let url = format!("{base}{uri}");
    let timeout = Duration::from_millis(state.config.ctrl_timeout_ms.max(100))
        + Duration::from_secs(extra_timeout_secs);
    let mut auth: Option<String> = None;
    let mut stale_retried = false;
    loop {
        let (status, challenges, text) =
            send_once(&url, method, body.as_deref(), auth.as_deref(), timeout).await?;
        if status != 401 {
            return Ok((status, text));
        }
        let challenge = challenges
            .iter()
            .find_map(|h| parse_digest_challenge(h))
            .ok_or_else(|| DevError::new("设备认证失败"))?;
        if challenge.realm != "asyncesp" {
            return Err(DevError::new("设备认证失败（非目标设备）"));
        }
        if auth.is_some() {
            if challenge.stale && !stale_retried {
                stale_retried = true;
            } else {
                return Err(DevError::new("设备认证失败"));
            }
        }
        auth = Some(
            digest_authorization(
                &challenge,
                method,
                uri,
                &target.user,
                &target.password,
                body.as_deref(),
            )
            .map_err(|_| DevError::new("设备认证失败"))?,
        );
    }
}

/// 原版 istargetdevice 探测（转发前置）：GET /mgr 带 Digest 后须 200。
/// 原版重试 3 次，此处单次（批量不放大请求量）。
async fn probe_device(state: &AppState, dev: &DeviceRecord) -> Result<(), DevError> {
    let (status, _) = digest_request(state, dev, "GET", "/mgr", None, 0).await?;
    if status == 200 {
        Ok(())
    } else {
        Err(DevError::new("设备认证失败"))
    }
}

/// If the authenticated device returned a JSON identity, inspect it before
/// treating the command as accepted. Empty/HTML legacy responses remain
/// unknown, not identity evidence.
fn check_write_response_identity(state:&AppState, dev:&DeviceRecord, text:&str) -> ApiResult<()> {
    if unambiguous_json(text) {
        if let Ok(value) = serde_json::from_str::<Value>(text) {
            crate::devices::verify_reported_identity(
                state, dev, &[&value, value.get("data").unwrap_or(&Value::Null)],
            )?;
        }
    }
    Ok(())
}

/// 应答 JSON 明确失败标记（修 F-02）；无标记/非 JSON 返回 None（不猜）。
fn explicit_failure(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text).ok()?;
    let obj = v.as_object()?;
    if obj.get("success") == Some(&Value::Bool(false)) {
        return Some("设备返回失败".to_string());
    }
    if let Some(code) = obj.get("code").and_then(|c| c.as_i64()) {
        if code != 0 {
            return Some(format!("设备返回失败（code={code}）"));
        }
    }
    None
}

/// 读配置：POST /mgr?a=getHtmlData_propfMgr，body 逐字复刻原版手拼
/// 未编码 keys（device_client.py:123），取 data.PROPF（键不对称照抄）。
async fn read_config(state: &AppState, dev: &DeviceRecord) -> Result<String, DevError> {
    crate::devices::verify_physical_target(state, dev).await.map_err(DevError::physical)?;
    let body = br#"keys={"keys": ["PROPF_1_1_1"]}"#.to_vec();
    let (status, text) = digest_request(
        state,
        dev,
        "POST",
        "/mgr?a=getHtmlData_propfMgr",
        Some(body),
        5,
    )
    .await?;
    if status != 200 {
        return Err(DevError::new("读取配置失败"));
    }
    if !unambiguous_json(&text) { return Err(DevError::new("设备配置应答无效或含重复字段")); }
    let v: Value = serde_json::from_str(&text).map_err(|_| DevError::new("读取配置失败"))?;
    let success = match v.get("success") {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().map(|i| i != 0).unwrap_or(false),
        _ => false,
    };
    if !success {
        return Err(DevError::new("读取配置失败"));
    }
    let propf = v
        .get("data")
        .and_then(|d| d.get("PROPF"))
        .ok_or_else(|| DevError::new("读取配置失败"))?;
    crate::devices::verify_reported_identity(
        state, dev, &[&v, v.get("data").unwrap_or(&Value::Null)],
    ).map_err(DevError::physical)?;
    match state.db.touch_instance(dev, now_ts(), "probe") {
        Ok(true) => {},
        Ok(false) => return Err(DevError::physical(ApiError::new(
            StatusCode::CONFLICT, "读取后设备身份已变化，请重新选择",
        ))),
        Err(_) => return Err(DevError::new("读取配置后无法核对设备登记信息")),
    }
    match propf {
        Value::String(s) => Ok(s.clone()),
        other => Ok(other.to_string()),
    }
}

/// 写配置：POST /mgr?a=updateProf，form hidden 三字段 + propf 全文。
async fn write_config(state: &AppState, dev: &DeviceRecord, content: &str) -> Result<(), DevError> {
    if config_main_json(content).is_none() { return Err(DevError::new("主配置 JSON 无效或含重复字段，已阻止写入")); }
    crate::devices::verify_physical_target(state, dev).await.map_err(DevError::physical)?;
    let body = form_body(&[
        ("hiddenWifi".into(), "1".into()),
        ("hiddenAdminPwd".into(), "1".into()),
        ("hiddenUserPwd".into(), "1".into()),
        ("propf".into(), content.to_string()),
    ]);
    let (status, text) =
        digest_request(state, dev, "POST", "/mgr?a=updateProf", Some(body), 10).await?;
    check_write_response_identity(state, dev, &text).map_err(DevError::post_dispatch_identity)?;
    if status != 200 {
        return Err(DevError::new(format!("写入配置失败（HTTP {status}）")));
    }
    if let Some(msg) = explicit_failure(&text) {
        return Err(DevError::new(msg));
    }
    Ok(())
}

// ---------- 配置变换（正则 / 预设 / 写入保护，原版 config.py 对等） ----------

fn config_main_json(content: &str) -> Option<Map<String, Value>> {
    let main = content.split(SEPARATOR).next().unwrap_or("").trim();
    if main.is_empty() || !unambiguous_json(main) {
        return None;
    }
    match serde_json::from_str::<Value>(main) {
        Ok(Value::Object(m)) if !m.is_empty() => Some(m),
        _ => None,
    }
}

/// 写入保护（原版 _validate_config_content 逐条对等）。
fn validate_config_content(original: &str, replaced: &str) -> Option<&'static str> {
    let original_main = config_main_json(original);
    let replaced_main = config_main_json(replaced);
    if original_main.is_none() { return Some("原主配置 JSON 无效或含重复字段，已阻止写入"); }
    if replaced_main.is_none() { return Some("替换后开头主配置 JSON 无效或含重复字段，已阻止写入"); }
    if original_main.is_some() && original.contains(SEPARATOR) && !replaced.contains(SEPARATOR) {
        return Some("替换后消息模板分隔符丢失，已阻止写入");
    }
    if matches!(replaced.trim(), "{}" | "") {
        return Some("替换结果为空配置，已阻止写入");
    }
    if let Some(m) = &replaced_main {
        if !m.contains_key("wps") || !m.contains_key("uip") {
            return Some("替换后主配置缺少关键字段，已阻止写入");
        }
    }
    None
}

/// Extract exactly the text fragments the shared redactor masks. Avoid a
/// separate parser which might miss newly recognized or quoted credentials.
fn extract_redacted_text_fragments(input: &str) -> Vec<(String, String)> {
    crate::devices::sensitive_text_spans(input)
        .into_iter()
        .map(|(key, range)| (key, input[range].to_owned()))
        .collect()
}

#[derive(PartialEq, Eq)]
struct UrlSensitiveParts {
    userinfo: Option<String>,
    secret_query_params: Vec<(String, String)>,
    redacted_text_fragments: Vec<(String, String)>,
}

/// 抽取 URL 中在 `redact_url_value` 里会被打码（预览不可见）的敏感片段：
/// 1) userinfo（scheme:// 到第一个 / ? # 之间最后一个 @ 之前的部分）；
/// 2) query 里被 `is_config_secret_key` 命中的非空参数（键+值）；
/// 3) `redact_sensitive_text` 会打码的片段（Bearer / 敏感键值）。
fn extract_url_sensitive_parts(s: &str) -> UrlSensitiveParts {
    let userinfo = s.find("://").and_then(|scheme_pos| {
        let auth_start = scheme_pos + 3;
        let rest = &s[auth_start..];
        let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        rest[..auth_end]
            .rfind('@')
            .map(|at_rel| rest[..at_rel].to_string())
    });
    let secret_query_params = match s.find('?') {
        Some(q_pos) => {
            let after_q = &s[q_pos + 1..];
            let query = match after_q.find('#') {
                Some(f) => &after_q[..f],
                None => after_q,
            };
            query
                .split('&')
                .filter_map(|pair| match pair.split_once('=') {
                    Some((k, v)) if !v.is_empty() && is_config_secret_query_key(k) => {
                        Some((k.to_string(), v.to_string()))
                    }
                    _ => None,
                })
                .collect()
        }
        None => Vec::new(),
    };
    let redacted_text_fragments = extract_redacted_text_fragments(s);
    UrlSensitiveParts {
        userinfo,
        secret_query_params,
        redacted_text_fragments,
    }
}

fn url_has_sensitive_parts(s: &str) -> bool {
    let parts = extract_url_sensitive_parts(s);
    parts.userinfo.is_some()
        || !parts.secret_query_params.is_empty()
        || !parts.redacted_text_fragments.is_empty()
}

fn url_sensitive_parts_changed(orig: &str, repl: &str) -> bool {
    extract_url_sensitive_parts(orig) != extract_url_sensitive_parts(repl)
}

fn entry_has_sensitive_value(k: &str, val: &Value) -> bool {
    if is_config_secret_key(k) && !val.is_object() && !val.is_array() {
        return true;
    }
    if is_config_url_key(k) {
        return match val {
            Value::String(s) => url_has_sensitive_parts(s),
            Value::Object(_) | Value::Array(_) => contains_sensitive_key(val),
            _ => true,
        };
    }
    contains_sensitive_key(val)
}

fn contains_sensitive_key(v: &Value) -> bool {
    match v {
        Value::Object(map) => map.iter().any(|(k, val)| entry_has_sensitive_value(k, val)),
        Value::Array(items) => items.iter().any(contains_sensitive_key),
        // 普通字符串也可能被 redact_json_value 里的 redact_sensitive_text 打码
        // （如 "Authorization: Bearer xxx" / "token=xxx"），必须计入
        Value::String(s) => !extract_redacted_text_fragments(s).is_empty(),
        _ => false,
    }
}

/// 递归比较两个 JSON 值内所有预览不可见的敏感配置是否发生变化（与 `redact_json_value` 同口径）：
/// - `is_config_secret_key` 且为标量（非 Object/Array）：整值比较；
/// - `is_config_secret_key` 且为 Object/Array：递归比较子项（不误杀可见非敏感子字段）；
/// - `is_config_url_key` 且为字符串：仅比较 URL 内不可见敏感片段（userinfo / 敏感 query 参数 /
///   `redact_sensitive_text` 命中片段），可见域名/路径变更放行；
/// - `is_config_url_key` 且为非字符串：Object/Array 递归，其余标量保守整值比较。
fn sensitive_values_changed(orig: &Value, repl: &Value) -> bool {
    match (orig, repl) {
        (Value::Object(o_map), Value::Object(r_map)) => {
            for (k, o_val) in o_map {
                if is_config_secret_key(k) && !o_val.is_object() && !o_val.is_array() {
                    if r_map.get(k.as_str()) != Some(o_val) {
                        return true;
                    }
                } else if is_config_url_key(k) {
                    match o_val {
                        Value::String(o_s) => match r_map.get(k.as_str()) {
                            Some(Value::String(r_s)) => {
                                if url_sensitive_parts_changed(o_s, r_s) {
                                    return true;
                                }
                            }
                            Some(r_val) => {
                                if url_has_sensitive_parts(o_s)
                                    || entry_has_sensitive_value(k, r_val)
                                {
                                    return true;
                                }
                            }
                            None => {
                                if url_has_sensitive_parts(o_s) {
                                    return true;
                                }
                            }
                        },
                        Value::Object(_) | Value::Array(_) => match r_map.get(k.as_str()) {
                            Some(r_val) => {
                                if (!r_val.is_object()
                                    && !r_val.is_array()
                                    && entry_has_sensitive_value(k, r_val))
                                    || sensitive_values_changed(o_val, r_val)
                                {
                                    return true;
                                }
                            }
                            None => {
                                if contains_sensitive_key(o_val) {
                                    return true;
                                }
                            }
                        },
                        _ => {
                            if r_map.get(k.as_str()) != Some(o_val) {
                                return true;
                            }
                        }
                    }
                } else {
                    match r_map.get(k.as_str()) {
                        Some(r_val) => {
                            if (is_config_secret_key(k)
                                && !r_val.is_object()
                                && !r_val.is_array())
                                || sensitive_values_changed(o_val, r_val)
                            {
                                return true;
                            }
                        }
                        None => {
                            if contains_sensitive_key(o_val) {
                                return true;
                            }
                        }
                    }
                }
            }
            for (k, r_val) in r_map {
                if !o_map.contains_key(k.as_str()) && entry_has_sensitive_value(k, r_val) {
                    return true;
                }
            }
            false
        }
        (Value::Array(o_arr), Value::Array(r_arr)) => {
            if o_arr.len() != r_arr.len() {
                return o_arr.iter().any(contains_sensitive_key)
                    || r_arr.iter().any(contains_sensitive_key);
            }
            o_arr
                .iter()
                .zip(r_arr.iter())
                .any(|(o_val, r_val)| sensitive_values_changed(o_val, r_val))
        }
        // 普通字符串（非敏感键名）：比较 redact_sensitive_text 会打码的片段是否变化
        (Value::String(o_s), Value::String(r_s)) => {
            extract_redacted_text_fragments(o_s) != extract_redacted_text_fragments(r_s)
        }
        _ => contains_sensitive_key(orig) || contains_sensitive_key(repl),
    }
}

/// 写前敏感值变更校验：检测 Transform::Regex 对原文执行替换后是否改动了
/// 主 JSON 中任一敏感键的值（预览中被打码不可见，防止「所见非所写」）。
fn sensitive_config_changed(original: &str, replaced: &str) -> bool {
    let main_changed = match (config_main_json(original), config_main_json(replaced)) {
        (Some(o_main), Some(r_main)) => {
            sensitive_values_changed(&Value::Object(o_main), &Value::Object(r_main))
        }
        (Some(_), None) => true,
        (None, Some(r_main)) => contains_sensitive_key(&Value::Object(r_main)),
        (None, None) => false,
    };
    if main_changed {
        return true;
    }
    // 分隔符后的模板段在预览里同样被 redact_sensitive_text 打码，写前也要比对
    // 被打码片段是否变化（如模板里带 Bearer/token= 时正则不得静默改掉）。
    let tail = |t: &str| -> String {
        t.split_once(SEPARATOR)
            .map(|(_, rest)| rest.to_string())
            .unwrap_or_default()
    };
    extract_redacted_text_fragments(&tail(original))
        != extract_redacted_text_fragments(&tail(replaced))
}

/// 预设 clean_message_templates 模板全文，逐字复制原版
/// backend/routes/config.py CLEAN_MESSAGE_TEMPLATES（sha256 见测试）。
const CLEAN_MESSAGE_TEMPLATES: &str = r#"~~--==~~--==
502
{
  "msgtype": "text",
  "text": {
    "content": "【短信外发成功】{{LN}}对方号码：{{phNum|$jsonEscape()}}{{LN}}短信内容：{{smsBd|$jsonEscape()}}{{LN}}发出时间：{{YMDHMS}}{{LN}}{{LN}}发出设备：{{{devName|$jsonEscape()}}}{{LN}}发出卡槽：{{msIsdn}}（卡{{slot}}）{{scName|$jsonEscape()}}"
  }
}
~~--==~~--==
603
{
  "msgtype": "text",
  "text": {
    "content": "【来电提醒】{{LN}}号码：{{phNum|$jsonEscape()}}{{LN}}通话时间：{{telStartTs|$ts2hhmmss(':')}} 至 {{telEndTs|$ts2hhmmss(':')}}{{LN}}{{LN}}来自设备：{{{devName|$jsonEscape()}}}{{LN}}卡槽：{{msIsdn}}（卡{{slot}}）{{scName|$jsonEscape()}}"
  }
}
~~--==~~--==
695
{
  "msgtype": "voice",
  "voice": { "media_id": "{{telMediaId}}" }
}
~~--==~~--==
501
{
  "msgtype": "text",
  "text": {
    "content": "{{smsBd|$jsonEscape()}}{{LN}}短信号码：{{phNum|$jsonEscape()}}{{LN}}短信时间：{{smsTs|$ts2yyyymmddhhmmss('-',':')}}{{LN}}{{LN}}来自设备：{{{devName|$jsonEscape()}}}{{LN}}卡槽：{{msIsdn}}（卡{{slot}}）{{scName|$jsonEscape()}}"
  }
}
~~--==~~--==
209
{
  "msgtype": "text",
  "text": {
    "content": "卡{{slot}}存在故障，请将卡放入手机检查原因！{{LN}}{{LN}}SIM卡信息：{{LN}}ICCID：{{iccId}}{{LN}}IMSI：{{imsi}}{{LN}}卡号：{{msIsdn}} {{scName|$jsonEscape()}}{{LN}}{{LN}}来自设备：{{{devName|$jsonEscape()}}}{{LN}}卡槽：卡{{slot}}"
  }
}
~~--==~~--==
205
{
  "msgtype": "text",
  "text": {
    "content": "卡{{slot}}已从设备中取出！{{LN}}{{LN}}SIM卡信息：{{LN}}ICCID：{{iccId}}{{LN}}IMSI：{{imsi}}{{LN}}卡号：{{msIsdn}} {{scName|$jsonEscape()}}{{LN}}{{LN}}来自设备：{{{devName|$jsonEscape()}}}{{LN}}卡槽：卡{{slot}}"
  }
}
~~--==~~--==
204
{
  "msgtype": "text",
  "text": {
    "content": "卡{{slot}}已就绪！{{LN}}{{LN}}SIM卡信息：{{LN}}ICCID：{{iccId}}{{LN}}IMSI：{{imsi}}{{LN}}卡号：{{msIsdn}} {{scName|$jsonEscape()}}{{LN}}信号强度：{{dbm}}%{{LN}}{{LN}}来自设备：{{{devName|$jsonEscape()}}}{{LN}}卡槽：卡{{slot}}"
  }
}
~~--==~~--==
102
{
  "msgtype": "text",
  "text": {
    "content": "【设备上线提醒】{{LN}}设备已通过 卡2 上线！{{LN}}{{LN}}SIM卡信息：{{LN}}ICCID：{{iccId}}{{LN}}IMSI：{{imsi}}{{LN}}卡号：{{msIsdn}} {{scName|$jsonEscape()}}{{LN}}信号强度：{{dbm}}%{{LN}}{{LN}}来自设备：{{{devName|$jsonEscape()}}}{{LN}}卡槽：卡{{slot}}"
  }
}
~~--==~~--==
101
{
  "msgtype": "text",
  "text": {
    "content": "【设备上线提醒】{{LN}}设备已通过 卡1 上线！{{LN}}{{LN}}SIM卡信息：{{LN}}ICCID：{{iccId}}{{LN}}IMSI：{{imsi}}{{LN}}卡号：{{msIsdn}} {{scName|$jsonEscape()}}{{LN}}信号强度：{{dbm}}%{{LN}}{{LN}}来自设备：{{{devName|$jsonEscape()}}}{{LN}}卡槽：卡{{slot}}"
  }
}
~~--==~~--==
100
{
  "msgtype": "text",
  "text": {
    "content": "【设备上线提醒】{{LN}}设备已通过 WiFi 上线！{{LN}}{{LN}}本机IP：{{ip}}{{LN}}WiFi热点：{{ssid|$jsonEscape()}}{{LN}}信号强度：{{dbm}}%{{LN}}{{LN}}来自设备：{{{devName|$jsonEscape()}}}"
  }
}"#;

fn apply_clean_template(config: &str) -> Option<String> {
    let main = config.split(SEPARATOR).next().unwrap_or("").trim_end();
    config_main_json(main)?;
    Some(format!("{main}\n\n{CLEAN_MESSAGE_TEMPLATES}"))
}

#[derive(Clone)]
enum Transform {
    Regex {
        pattern: String,
        replacement: String,
        flags: String,
    },
    Preset {
        preset: String,
    },
}

impl Transform {
    fn kind(&self) -> &'static str {
        match self {
            Transform::Regex { .. } => "regex",
            Transform::Preset { .. } => "preset",
        }
    }
}

/// 对一份配置做变换，返回 (replaced, hits)。hits 仅正则有值：
/// 通过垫片单遍完成替换与命中计数，避免对同一配置跑两遍 replace_all。
fn apply_transform(
    t: &Transform,
    compiled: Option<&regex_shim::CompiledUserRegex>,
    config: &str,
) -> Result<(String, Option<usize>), String> {
    match t {
        Transform::Regex { replacement, .. } => {
            let re = compiled.ok_or_else(|| "正则表达式或标志位无效".to_string())?;
            let (replaced, hits) = re
                .replace_all_with_hits(config, replacement)
                .map_err(|e| format!("正则表达式或标志位无效：{e}"))?;
            Ok((replaced, Some(hits)))
        }
        Transform::Preset { preset } => {
            if preset != "clean_message_templates" {
                return Err("未知配置预设".to_string());
            }
            apply_clean_template(config)
                .map(|r| (r, None))
                .ok_or_else(|| "主配置 JSON 无效，不能应用预设".to_string())
        }
    }
}

/// serde_json::Value silently collapses duplicate object keys. Devices may
/// interpret the first duplicate instead of the last, so cannot preview such
/// documents unambiguously. Validate the main JSON recursively before masking.
fn unambiguous_json(input: &str) -> bool {
    use serde::de::{self, MapAccess, SeqAccess, Visitor};
    struct UniqueJson;
    impl<'de> serde::Deserialize<'de> for UniqueJson {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct UniqueVisitor;
            impl<'de> Visitor<'de> for UniqueVisitor {
                type Value = UniqueJson;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("JSON with unique object keys")
                }
                fn visit_bool<E: de::Error>(self, _: bool) -> Result<UniqueJson, E> { Ok(UniqueJson) }
                fn visit_i64<E: de::Error>(self, _: i64) -> Result<UniqueJson, E> { Ok(UniqueJson) }
                fn visit_u64<E: de::Error>(self, _: u64) -> Result<UniqueJson, E> { Ok(UniqueJson) }
                fn visit_f64<E: de::Error>(self, _: f64) -> Result<UniqueJson, E> { Ok(UniqueJson) }
                fn visit_str<E: de::Error>(self, _: &str) -> Result<UniqueJson, E> { Ok(UniqueJson) }
                fn visit_unit<E: de::Error>(self) -> Result<UniqueJson, E> { Ok(UniqueJson) }
                fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<UniqueJson, S::Error> {
                    while seq.next_element::<UniqueJson>()?.is_some() {}
                    Ok(UniqueJson)
                }
                fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<UniqueJson, M::Error> {
                    let mut keys = HashSet::new();
                    while let Some(key) = map.next_key::<String>()? {
                        if !keys.insert(key) { return Err(de::Error::custom("duplicate object key")); }
                        map.next_value::<UniqueJson>()?;
                    }
                    Ok(UniqueJson)
                }
            }
            d.deserialize_any(UniqueVisitor)
        }
    }
    serde_json::from_str::<UniqueJson>(input.trim()).is_ok()
}

fn unambiguous_main(config: &str) -> bool {
    let main = config.split_once(SEPARATOR).map(|(m,_)| m).unwrap_or(config);
    unambiguous_json(main)
}

/// Validate exactly the candidate which would be written. Produce the display
/// ONLY from masked inputs, never a user-controlled transform of clear secrets.
fn preview_candidate(
    t: &Transform,
    compiled: Option<&regex_shim::CompiledUserRegex>,
    original: &str,
) -> Result<(String, String, String, Option<usize>), String> {
    // Never transform an unparseable main config: text masking alone cannot
    // reliably identify all embedded credentials in an invalid JSON document.
    if config_main_json(original).is_none() || !unambiguous_main(original) {
        return Err("主配置 JSON 无效或含重复字段，不能预览".into());
    }
    let (candidate, raw_hits) = apply_transform(t, compiled, original)?;
    if matches!(t, Transform::Regex { .. }) && sensitive_config_changed(original, &candidate) {
        return Err("正则命中已打码的敏感配置，已阻止替换；请逐台手动编辑".into());
    }
    if !unambiguous_main(&candidate) {
        return Err("替换后主配置 JSON 无效或含重复字段，已阻止替换".into());
    }
    if let Some(msg) = validate_config_content(original, &candidate) {
        return Err(msg.into());
    }
    let original_r = redact_config(original);
    let (masked_candidate, masked_hits) = apply_transform(t, compiled, &original_r)?;
    if config_main_json(&masked_candidate).is_none() || !unambiguous_main(&masked_candidate) {
        return Err("脱敏预览与实际替换结果不一致，已阻止替换".into());
    }
    // Normalize the masked candidate as well. If the regex depended on whitespace,
    // original key order, secret contents or copied hidden values, fail closed
    // rather than disclose or show a preview different from the actual write.
    let replaced_r = redact_config(&masked_candidate);
    if replaced_r != redact_config(&candidate) || raw_hits != masked_hits
        || (matches!(t, Transform::Regex { .. })
            && (original_r == replaced_r) != (original == candidate))
        || (original_r == replaced_r && !config_equivalent(original, &candidate))
    {
        return Err("脱敏预览与实际替换结果不一致，已阻止替换".into());
    }
    Ok((candidate, original_r, replaced_r, masked_hits))
}

/// diff 摘要：公共前后缀行裁剪后的增删行数 + 首处变更片段（已打码截断）。
fn diff_summary(original_redacted: &str, replaced_redacted: &str) -> Value {
    let o: Vec<&str> = original_redacted.lines().collect();
    let r: Vec<&str> = replaced_redacted.lines().collect();
    let mut prefix = 0;
    while prefix < o.len() && prefix < r.len() && o[prefix] == r[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < o.len() - prefix
        && suffix < r.len() - prefix
        && o[o.len() - 1 - suffix] == r[r.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let removed = o.len() - prefix - suffix;
    let added = r.len() - prefix - suffix;
    let snippet = |lines: &[&str], start: usize, count: usize| -> String {
        let s: String = lines
            .iter()
            .skip(start)
            .take(count.min(3))
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        let s: String = s.chars().take(300).collect();
        s
    };
    json!({
        "removed_lines": removed,
        "added_lines": added,
        "removed_snippet": snippet(&o, prefix, removed),
        "added_snippet": snippet(&r, prefix, added),
    })
}

// ---------- 预览快照 ----------

/// v5.2.1 P0-1：预览逐台绑定设备身份（instance_id+dev_id+mac+ip，
/// 预览时缺失记 missing）。执行前整批核对，任一变化/消失/新出现
/// 409 零写入——同 id 复用、默认配置相同的替换设备也写不进去。
struct PreviewItem {
    id: i64,
    ip: String,
    port: i64,
    instance_id: String,
    dev_id: String,
    mac: String,
    missing: bool,
    ok: bool,
    changed: bool,
    original_hash: String,
    replaced_hash: String,
    error: String,
}

impl PreviewItem {
    fn missing(id: i64, error: String) -> Self {
        PreviewItem {
            id,
            ip: String::new(),
            port: 0,
            instance_id: String::new(),
            dev_id: String::new(),
            mac: String::new(),
            missing: true,
            ok: false,
            changed: false,
            original_hash: String::new(),
            replaced_hash: String::new(),
            error,
        }
    }
    fn for_device(dev: &DeviceRecord) -> Self {
        PreviewItem {
            id: dev.id,
            ip: dev.ip.trim().to_string(),
            port: dev.port,
            instance_id: dev.instance_id.trim().to_string(),
            dev_id: dev.dev_id.trim().to_string(),
            mac: dev.mac.trim().to_ascii_lowercase(),
            missing: false,
            ok: false,
            changed: false,
            original_hash: String::new(),
            replaced_hash: String::new(),
            error: String::new(),
        }
    }
    /// 与当前 DB 行严格比对身份（mac 大小写不敏感，其余精确；
    /// 空->非空也算变化，fail-closed 要求重新预览）。
    fn identity_matches(&self, dev: &DeviceRecord) -> bool {
        !self.missing
            && confirmed_device(dev)
            && self.port == dev.port
            && !self.instance_id.is_empty()
            && dev.instance_id.trim() == self.instance_id
            && dev.dev_id.trim() == self.dev_id
            && dev.mac.trim().eq_ignore_ascii_case(&self.mac)
            && dev.ip.trim() == self.ip
    }
    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "ip": self.ip, "port":self.port, "ok": self.ok,
            "instance_id": self.instance_id, "dev_id": self.dev_id,
            "mac": self.mac, "missing": self.missing,
            "changed": self.changed,
            "original_hash": self.original_hash,
            "replaced_hash": self.replaced_hash,
            "error": self.error,
        })
    }
    fn from_json(v: &Value) -> Option<Self> {
        // 旧版预览（无身份字段）：instance_id 空 -> 身份核对必失败
        // 409 重新预览，fail-closed，不兼容放行。
        Some(PreviewItem {
            id: v.get("id")?.as_i64()?,
            ip: v.get("ip")?.as_str()?.to_string(),
            port: v.get("port").and_then(Value::as_i64).unwrap_or(0),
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
            ok: v.get("ok")?.as_bool()?,
            changed: v.get("changed")?.as_bool()?,
            original_hash: v.get("original_hash")?.as_str()?.to_string(),
            replaced_hash: v.get("replaced_hash")?.as_str()?.to_string(),
            error: v.get("error")?.as_str()?.to_string(),
        })
    }
}

/// P0-1 整批身份核对：消失/新出现/身份任一变化 -> Err(该 id)。
fn verify_preview_identities(state: &AppState, items: &[PreviewItem]) -> Result<(), i64> {
    for item in items {
        match state.db.get_device(item.id) {
            Ok(Some(dev)) => {
                if item.missing || !item.identity_matches(&dev) {
                    return Err(item.id);
                }
            }
            Ok(None) => {
                if !item.missing {
                    return Err(item.id);
                }
            }
            Err(_) => return Err(item.id),
        }
    }
    Ok(())
}

fn binding_hash(ids: &[i64], t: &Transform, items: &[PreviewItem]) -> String {
    let mut s = format!("kind={}\nids={ids:?}\n", t.kind());
    match t {
        Transform::Regex {
            pattern,
            replacement,
            flags,
        } => s.push_str(&format!(
            "pattern={}\nreplacement={}\nflags={}\n",
            sha256_hex(pattern),
            sha256_hex(replacement),
            flags
        )),
        Transform::Preset { preset } => s.push_str(&format!("preset={preset}\n")),
    }
    for it in items {
        s.push_str(&format!(
            "{}:{}:{}:{}:{}:{}:{}:{}\n",
            it.id,
            it.ok,
            it.original_hash,
            it.replaced_hash,
            it.instance_id,
            it.dev_id,
            it.mac,
            it.missing
        ));
    }
    sha256_hex(&s)
}

fn store_preview(
    state: &AppState,
    ids: &[i64],
    t: &Transform,
    items: &[PreviewItem],
) -> ApiResult<String> {
    ensure_tables(state)?;
    let preview_id = crate::auth::new_token().map_err(|_| ApiError::internal("服务器内部错误"))?;
    let (pattern, replacement, flags, preset) = match t {
        Transform::Regex {
            pattern,
            replacement,
            flags,
        } => (pattern.as_str(), replacement.as_str(), flags.as_str(), ""),
        Transform::Preset { preset } => ("", "", "", preset.as_str()),
    };
    let now = now_ts();
    let conn = state.db.lock_conn();
    conn.execute(
        "INSERT INTO config_previews(preview_id,created_ts,expires_ts,kind,device_ids,\
         pattern,replacement,flags,preset,binding_hash,items,consumed) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,0)",
        rusqlite::params![
            preview_id,
            now,
            now + PREVIEW_TTL_SECS,
            t.kind(),
            serde_json::to_string(ids).unwrap_or_default(),
            pattern,
            replacement,
            flags,
            preset,
            binding_hash(ids, t, items),
            serde_json::to_string(&items.iter().map(|i| i.to_json()).collect::<Vec<_>>())
                .unwrap_or_default(),
        ],
    )
    .map_err(|_| ApiError::internal("服务器内部错误"))?;
    Ok(preview_id)
}

struct StoredPreview {
    ids: Vec<i64>,
    transform: Transform,
    items: Vec<PreviewItem>,
}

/// 取出并消费预览快照（一次性）：不存在/过期/已消费/类型不符 → 409；
/// 请求参数与快照不一致 → 409。校验通过才标记 consumed。
fn consume_preview(
    state: &AppState,
    preview_id: &str,
    req_ids: &[i64],
    req_transform: &Transform,
) -> ApiResult<StoredPreview> {
    ensure_tables(state)?;
    let conflict = |msg: &str| ApiError::new(StatusCode::CONFLICT, msg.to_string());
    let row = {
        let conn = state.db.lock_conn();
        conn.query_row(
            "SELECT expires_ts,kind,device_ids,pattern,replacement,flags,preset,items,consumed \
             FROM config_previews WHERE preview_id=?1",
            rusqlite::params![preview_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            },
        )
        .ok()
    };
    let Some((expires, kind, ids_json, pattern, replacement, flags, preset, items_json, consumed)) =
        row
    else {
        return Err(conflict("预览快照不存在或已过期，请重新预览"));
    };
    if consumed != 0 || expires < now_ts() {
        return Err(conflict("预览快照不存在或已过期，请重新预览"));
    }
    if kind != req_transform.kind() {
        return Err(conflict("预览与写入模式不一致，请重新预览"));
    }
    let ids: Vec<i64> = serde_json::from_str(&ids_json).unwrap_or_default();
    let mut a = ids.clone();
    let mut b = req_ids.to_vec();
    a.sort_unstable();
    b.sort_unstable();
    if a != b {
        return Err(conflict("设备集与预览不一致，请重新预览"));
    }
    let transform = match req_transform {
        Transform::Regex {
            pattern: p,
            replacement: r,
            flags: f,
        } => {
            if *p != pattern || *r != replacement || *f != flags {
                return Err(conflict("正则参数与预览不一致，请重新预览"));
            }
            Transform::Regex {
                pattern,
                replacement,
                flags,
            }
        }
        Transform::Preset { preset: p } => {
            if *p != preset {
                return Err(conflict("预设与预览不一致，请重新预览"));
            }
            Transform::Preset { preset }
        }
    };
    let items: Vec<PreviewItem> = serde_json::from_str::<Vec<Value>>(&items_json)
        .unwrap_or_default()
        .iter()
        .filter_map(PreviewItem::from_json)
        .collect();
    if items.len() != ids.len() || items.iter().any(|item| item.ok && !item.replaced_hash.starts_with("raw-v1:")) {
        return Err(conflict("预览快照损坏，请重新预览"));
    }
    // v5.2.1 P0-1：执行前整批身份核对（instance/dev_id/mac/ip，
    // 含 !changed 与预览失败台），任一变化/消失/新出现 409 零写入。
    if verify_preview_identities(state, &items).is_err() {
        return Err(conflict("设备身份已变化，请重新预览"));
    }
    // 单条带未消费+未过期条件的 UPDATE 原子抢占，查受影响行数——
    // 并发消费同一预览只有一个成功（单胜者）。
    let claimed = {
        let conn = state.db.lock_conn();
        conn.execute(
            "UPDATE config_previews SET consumed=1 \
             WHERE preview_id=?1 AND consumed=0 AND expires_ts>=?2",
            rusqlite::params![preview_id, now_ts()],
        )
        .map_err(|_| ApiError::internal("服务器内部错误"))?
    };
    if claimed != 1 {
        return Err(conflict("预览快照不存在或已过期，请重新预览"));
    }
    // 抢占后复核：核对与抢占之间身份被替换同样 409（预览已烧毁，
    // fail-closed 重新预览）；逐台执行前锁内再复核见 write_one。
    if verify_preview_identities(state, &items).is_err() {
        return Err(conflict("设备身份已变化，请重新预览"));
    }
    Ok(StoredPreview {
        ids,
        transform,
        items,
    })
}

// ---------- 批量配置：读 ----------

async fn config_read(
    State(state): State<Arc<AppState>>,
    ClientIp(client_ip): ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_body(&body)?;
    let ids = parse_device_ids(&body, "单次批量配置不得超过 64 台")?;
    let reveal = body.get("reveal") == Some(&Value::Bool(true));
    if reveal && body.get("confirm") != Some(&Value::Bool(true)) {
        return Err(ApiError::bad_request(
            "查看未打码配置需强确认（reveal:true 且 confirm:true）",
        ));
    }
    let targets = load_targets(&state, &ids)?;
    verify_selection(&targets, expected_instances(&body, &ids, false)?)?;
    let st = state.clone();
    let configs = run_batch(targets, move |t| {
        let st = st.clone();
        async move {
            match t {
                Target::Missing(id) => missing_result(id),
                Target::Found(dev) => {
                    let lock = device_write_lock(dev.id);
                    let _guard = lock.lock().await;
                    let dev = match st.db.get_device(dev.id) {
                        Ok(Some(fresh)) if capture_forward_identity(&fresh) == capture_forward_identity(&dev)
                            && confirmed_device(&fresh) => fresh,
                        _ => return json!({"id":dev.id, "ip":dev.ip,"ok":false,"error":"设备身份已变化，请重新选择设备"}),
                    };
                    match read_config(&st, &dev).await {
                    Ok(cfg) if !reveal && config_main_json(&cfg).is_none() => json!({
                        "id": dev.id, "ip": dev.ip, "ok": false,
                        "error": "主配置 JSON 无效或含重复字段，无法安全脱敏；如需诊断，请明确确认查看未打码配置"
                    }),
                    Ok(cfg) => json!({
                        "id": dev.id, "ip": dev.ip, "ok": true,
                        "config": if reveal { cfg.clone() } else { redact_config(&cfg) },
                        "redacted": !reveal,
                        "config_hash": sha256_hex(&cfg),
                    }),
                    Err(e) => json!({"id": dev.id, "ip": dev.ip, "ok": false, "error": e.msg}),
                    }
                },
            }
        }
    })
    .await;
    if reveal {
        audit(
            &state,
            "config_read_reveal",
            None,
            &client_ip,
            &format!("count={} ids={ids:?}", ids.len()),
        );
    }
    Ok(json_ok(json!({"configs": configs})))
}

// ---------- 批量配置：预览 ----------

fn parse_regex_transform(body: &Value) -> ApiResult<Transform> {
    let pattern = opt_string(body, "pattern")?;
    let replacement = opt_string(body, "replacement")?;
    let flags = opt_string(body, "flags")?;
    if pattern.is_empty() {
        return Err(ApiError::bad_request("正则表达式不能为空"));
    }
    if pattern.chars().count() > regex_shim::MAX_PATTERN_CHARS {
        return Err(ApiError::bad_request("正则表达式过长"));
    }
    if replacement.chars().count() > regex_shim::MAX_REPLACEMENT_CHARS {
        return Err(ApiError::bad_request("替换内容过长"));
    }
    Ok(Transform::Regex {
        pattern,
        replacement,
        flags,
    })
}

async fn do_preview(
    state: Arc<AppState>,
    client_ip: String,
    ids: Vec<i64>,
    transform: Transform,
    targets: Vec<Target>,
) -> ApiResult<Response> {
    // 预览入口轻量限流（复用 platform 原子限流，fail-closed）
    let rate_key = if client_ip.is_empty() {
        "unknown"
    } else {
        client_ip.as_str()
    };
    match rate_check_and_add(
        &state,
        "config_preview",
        rate_key,
        PREVIEW_RATE_LIMIT,
        PREVIEW_RATE_PERIOD_SECS,
    ) {
        Ok(true) => {}
        Ok(false) => {
            return Err(ApiError::too_many_requests(
                "配置预览过于频繁，请稍后再试",
            ));
        }
        Err(_) => return Err(ApiError::internal("限流服务异常，请稍后重试")),
    }
    audit(
        &state,
        "config_preview",
        None,
        &client_ip,
        &format!("count={} kind={}", ids.len(), transform.kind()),
    );
    // 正则先编译：编译失败逐台报错（原版语义），不读设备。
    let compiled: Option<Arc<regex_shim::CompiledUserRegex>> = match &transform {
        Transform::Regex { pattern, flags, .. } => match regex_shim::compile(pattern, flags) {
            Ok(c) => Some(Arc::new(c)),
            Err(e) => {
                let previews: Vec<Value> = targets
                    .iter()
                    .map(|t| match t {
                        Target::Missing(id) => missing_result(*id),
                        Target::Found(dev) => json!({
                            "id": dev.id, "ip": dev.ip, "ok": false,
                            "error": format!("正则表达式或标志位无效：{e}"),
                        }),
                    })
                    .collect();
                let items: Vec<PreviewItem> = targets
                    .iter()
                    .map(|t| match t {
                        Target::Missing(id) => PreviewItem::missing(*id, "设备不存在".into()),
                        Target::Found(dev) => {
                            let mut it = PreviewItem::for_device(dev);
                            it.error = format!("正则表达式或标志位无效：{e}");
                            it
                        }
                    })
                    .collect();
                let preview_id = store_preview(&state, &ids, &transform, &items)?;
                return Ok(json_ok(json!({
                    "preview_id": preview_id,
                    "expires_in": PREVIEW_TTL_SECS,
                    "previews": previews,
                })));
            }
        },
        Transform::Preset { .. } => None,
    };

    let st = state.clone();
    let tr = Arc::new(transform.clone());
    let results = run_batch(targets, move |t| {
        let st = st.clone();
        let tr = tr.clone();
        let compiled = compiled.clone();
        async move {
            match t {
                Target::Missing(id) => {
                    let mut v = missing_result(id);
                    v["__item"] = PreviewItem::missing(id, "设备不存在".into()).to_json();
                    v
                }
                Target::Found(dev) => {
                    let fail = |msg: String| {
                        let mut it = PreviewItem::for_device(&dev);
                        it.error = msg.clone();
                        json!({
                            "id": dev.id, "ip": dev.ip, "ok": false, "error": msg,
                            "__item": it.to_json(),
                        })
                    };
                    let lock = device_write_lock(dev.id);
                    let _guard = lock.lock().await;
                    let fresh = match st.db.get_device(dev.id) {
                        Ok(Some(fresh)) if capture_forward_identity(&fresh) == capture_forward_identity(&dev)
                            && confirmed_device(&fresh) => fresh,
                        _ => return fail("设备身份已变化，请重新选择设备".into()),
                    };
                    let cfg = match read_config(&st, &fresh).await {
                        Ok(c) => c,
                        Err(e) => return fail(e.msg),
                    };
                    match preview_candidate(&tr, compiled.as_deref(), &cfg) {
                        Ok((candidate, original_r, replaced_r, hits)) => {
                            let changed = original_r != replaced_r;
                            let mut it = PreviewItem::for_device(&dev);
                            it.ok = true;
                            it.changed = changed;
                            it.original_hash = sha256_hex(&cfg);
                            it.replaced_hash = raw_preview_hash(&candidate);
                            json!({
                                "id": dev.id, "ip": dev.ip, "ok": true,
                                "original": original_r,
                                "replaced": replaced_r,
                                "redacted": true,
                                "changed": changed,
                                "hits": hits,
                                "diff": diff_summary(&original_r, &replaced_r),
                                "__item": it.to_json(),
                            })
                        }
                        Err(msg) => fail(msg),
                    }
                }
            }
        }
    })
    .await;
    let mut previews = Vec::with_capacity(results.len());
    let mut items = Vec::with_capacity(results.len());
    for mut v in results {
        let item = v.as_object_mut().and_then(|m| m.remove("__item"));
        match item.as_ref().and_then(PreviewItem::from_json) {
            Some(it) => items.push(it),
            // 批量任务 panic 等无 __item：补身份未知 item，执行时
            // 身份核对必失败 409（fail-closed），不静默少台。
            None => {
                let mut it = PreviewItem::missing(
                    v.get("id").and_then(|x| x.as_i64()).unwrap_or(0),
                    "批量任务异常".into(),
                );
                it.missing = false;
                it.ip = v
                    .get("ip")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                items.push(it);
            }
        }
        previews.push(v);
    }
    let preview_id = store_preview(&state, &ids, &transform, &items)?;
    Ok(json_ok(json!({
        "preview_id": preview_id,
        "expires_in": PREVIEW_TTL_SECS,
        "previews": previews,
    })))
}

async fn config_preview(
    State(state): State<Arc<AppState>>,
    ClientIp(client_ip): ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_body(&body)?;
    let transform = parse_regex_transform(&body)?;
    let ids = parse_device_ids(&body, "单次批量配置不得超过 64 台")?;
    let targets = load_targets(&state, &ids)?;
    verify_selection(&targets, expected_instances(&body, &ids, false)?)?;
    do_preview(state, client_ip, ids, transform, targets).await
}

async fn config_preset_preview(
    State(state): State<Arc<AppState>>,
    ClientIp(client_ip): ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_body(&body)?;
    let ids = parse_device_ids(&body, "单次批量配置不得超过 64 台")?;
    let preset = match body.get("preset") {
        None | Some(Value::Null) => "clean_message_templates".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err(ApiError::bad_request("请求体格式错误")),
    };
    let targets = load_targets(&state, &ids)?;
    verify_selection(&targets, expected_instances(&body, &ids, false)?)?;
    do_preview(state, client_ip, ids, Transform::Preset { preset }, targets).await
}

// ---------- 批量配置：写入（快照绑定 + 写前落库 + 回读 + 回滚必检） ----------

fn insert_snapshot(
    state: &AppState,
    preview_id: &str,
    dev: &DeviceRecord,
    original: &str,
    replaced_hash: &str,
) -> Result<i64, String> {
    let conn = state.db.lock_conn();
    conn.execute(
        "INSERT INTO config_snapshots(ts,preview_id,device_id,ip,original_config,\
         original_hash,replaced_hash,status,binding) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        rusqlite::params![
            now_ts(),
            preview_id,
            dev.id,
            dev.ip,
            original,
            sha256_hex(original),
            replaced_hash,
            if preview_id=="manual" { "manual" } else { "pending" },
            snapshot_binding(dev),
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

fn set_snapshot_status(state: &AppState, snapshot_id: i64, status: &str) {
    { let conn = state.db.lock_conn();
        let _ = conn.execute(
            "UPDATE config_snapshots SET status=?1 WHERE id=?2",
            rusqlite::params![status, snapshot_id],
        );
    }
}

/// 回读一致判定：精确相等，或主 JSON 语义相等且模板段 trim 后相等
/// （容忍设备重排版；真机是否规范化未验证，严格相等为首选判据）。
fn config_equivalent(a: &str, b: &str) -> bool {
    let (Some(am), Some(bm)) = (config_main_json(a), config_main_json(b)) else {
        // Exact bytes alone do not prove equivalent device semantics when a
        // malformed or duplicate-key document is ambiguous.
        return false;
    };
    let ar = a.split_once(SEPARATOR).map(|(_, r)| r).unwrap_or("");
    let br = b.split_once(SEPARATOR).map(|(_, r)| r).unwrap_or("");
    am == bm && ar.trim() == br.trim()
}

/// 单台写入全流程。返回逐台 result（不含任何配置原文/密钥）。
async fn write_one(
    state: &AppState,
    preview_id: &str,
    dev: &DeviceRecord,
    item: &PreviewItem,
    transform: &Transform,
    compiled: Option<&regex_shim::CompiledUserRegex>,
    client_ip: &str,
) -> Value {
    // v5.2.1 P1-2/P0-1：调用方持 per-device 锁；锁内重读 DB 行并
    // 复核身份（含 !changed/预览失败分支），核对后被替换/删除
    // 一律不写。后续一律用锁内新鲜行（ip/端口/凭据）。
    let fresh = match state.db.get_device(dev.id) {
        Ok(Some(d)) if item.identity_matches(&d) => d,
        _ => {
            return json!({
                "id": dev.id, "ip": dev.ip, "ok": false, "changed": false,
                "error": "设备身份已变化，已跳过，请重新预览",
            });
        }
    };
    let dev = &fresh;
    let base = |ok: bool| json!({"id": dev.id, "ip": dev.ip, "ok": ok});
    if !item.ok {
        let mut v = base(false);
        v["error"] = json!(if item.error.is_empty() {
            "预览失败，未写入".to_string()
        } else {
            item.error.clone()
        });
        v["changed"] = json!(false);
        return v;
    }
    if !item.changed {
        let mut v = base(true);
        v["changed"] = json!(false);
        return v;
    }
    // 写前重读，与预览哈希比对：配置已变则跳过（确认集=执行集）。
    let original = match read_config(state, dev).await {
        Ok(c) => c,
        Err(e) => {
            let mut v = base(false);
            v["error"] = json!(e.msg);
            v["changed"] = json!(false);
            return v;
        }
    };
    if sha256_hex(&original) != item.original_hash {
        let mut v = base(false);
        v["error"] = json!("配置已变化（与预览不一致），已跳过，请重新预览");
        v["changed"] = json!(false);
        return v;
    }
    let replaced = match apply_transform(transform, compiled, &original) {
        Ok((r, _)) => r,
        Err(msg) => {
            let mut v = base(false);
            v["error"] = json!(msg);
            v["changed"] = json!(false);
            return v;
        }
    };
    // Bind the actual raw candidate, not an independently transformed preview.
    // Pre-upgrade previews contain an unprefixed masked hash and cannot pass.
    if raw_preview_hash(&replaced) != item.replaced_hash {
        let mut v = base(false);
        v["error"] = json!("替换结果与预览不一致，已跳过，请重新预览");
        v["changed"] = json!(false);
        return v;
    }
    if let Some(msg) = validate_config_content(&original, &replaced) {
        let mut v = base(false);
        v["error"] = json!(msg);
        v["changed"] = json!(false);
        return v;
    }
    if matches!(transform, Transform::Regex { .. })
        && sensitive_config_changed(&original, &replaced)
    {
        let mut v = base(false);
        v["error"] = json!("正则命中已打码的敏感配置，已阻止写入；请逐台手动编辑");
        v["changed"] = json!(false);
        return v;
    }
    let action = match transform {
        Transform::Regex { .. } => "config_write",
        Transform::Preset { .. } => "config_preset_write",
    };
    commit_version(state, preview_id, dev, original, replaced, action, client_ip).await
}

// Shared by preview writes and restores, always under the device write lock.
async fn commit_version(
    state: &AppState,
    preview_id: &str,
    dev: &DeviceRecord,
    original: String,
    replaced: String,
    action: &str,
    client_ip: &str,
) -> Value {
    let base = |ok: bool| json!({"id": dev.id, "ip": dev.ip, "ok": ok});
    // Reject ambiguous configuration even if a pre-5.9 snapshot/preview
    // could have stored it. No snapshot or device write before validation.
    if let Some(reason) = validate_config_content(
        if action == "config_restore" { &replaced } else { &original }, &replaced,
    ).or_else(|| validate_config_content(&original, &original)) {
        let mut v = base(false);
        v["error"] = json!(reason);
        v["changed"] = json!(false);
        return v;
    }
    // 写前快照落库；落库失败不写设备（无恢复点不冒险）。
    let snapshot_id = match insert_snapshot(state, preview_id, dev, &original, &sha256_hex(&replaced))
    {
        Ok(id) => id,
        Err(_) => {
            let mut v = base(false);
            v["error"] = json!("写前快照落库失败，已阻止写入");
            v["changed"] = json!(false);
            return v;
        }
    };
    let fail_with_rollback =
        |state: &AppState, reason: String, rollback: &str, status: &str| -> Value {
            set_snapshot_status(state, snapshot_id, status);
            let mut v = base(false);
            v["changed"] = json!(true);
            v["snapshot_id"] = json!(snapshot_id);
            v["rollback"] = json!(rollback);
            v["rolled_back"] = json!(rollback == "ok");
            v["error"] = json!(reason);
            v
        };
    if let Err(e) = write_config(state, dev, &replaced).await {
        // A rejected physical preflight is definitively before dispatch.
        // Never let rollback overwrite a coincidental external configuration.
        if e.physical_error {
            set_snapshot_status(state, snapshot_id, "not_dispatched");
            let mut v = base(false);
            v["changed"] = json!(false);
            v["snapshot_id"] = json!(snapshot_id);
            v["error"] = json!(e.msg);
            return v;
        }
        // A write response from a different/changed registration is a
        // post-dispatch uncertainty, not a claim that no command was sent.
        // Never send another command to an unverified target to roll back.
        if e.post_dispatch_identity_error {
            return fail_with_rollback(state, "下发后设备身份冲突，结果未知，未尝试覆盖配置，请人工核查设备".into(),
                "conflict", "rollback_conflict");
        }
        // 下发失败：设备状态未知（可能已写入），尝试回滚并必检。
        return match rollback(state, dev, &original, &replaced).await {
            RollbackOutcome::Ok => fail_with_rollback(
                state,
                format!("{}，已回滚原配置", e.msg),
                "ok",
                "rolled_back",
            ),
            RollbackOutcome::Conflict => fail_with_rollback(
                state,
                format!(
                    "{}，且回滚冲突：设备配置已被其它写入修改，未覆盖，需人工处理（快照 id={snapshot_id}）",
                    e.msg
                ),
                "conflict",
                "rollback_conflict",
            ),
            RollbackOutcome::Failed => fail_with_rollback(
                state,
                format!("{}，且回滚失败，需人工处理（快照 id={snapshot_id}）", e.msg),
                "failed",
                "rollback_failed",
            ),
        };
    }
    // 回读验证：与预期不一致（或回读失败/结构校验失败）自动回滚。
    let readback = read_config(state, dev).await;
    let verify_err: Option<String> = match &readback {
        Ok(saved) => {
            if !config_equivalent(saved, &replaced) {
                Some("写入后回读与预期不一致".to_string())
            } else if let Some(msg) = validate_config_content(
                // A verified full snapshot defines the expected template structure.
                if action == "config_restore" { &replaced } else { &original }, saved,
            ) {
                Some(format!("写入后校验失败：{msg}"))
            } else {
                None
            }
        }
        Err(_) => Some("写入后读取校验失败".to_string()),
    };
    if let Some(reason) = verify_err {
        return match rollback(state, dev, &original, &replaced).await {
            RollbackOutcome::Ok => fail_with_rollback(
                state,
                format!("{reason}，已回滚原配置"),
                "ok",
                "rolled_back",
            ),
            RollbackOutcome::Conflict => fail_with_rollback(
                state,
                format!(
                    "{reason}，且回滚冲突：设备配置已被其它写入修改，未覆盖，需人工处理（快照 id={snapshot_id}）"
                ),
                "conflict",
                "rollback_conflict",
            ),
            RollbackOutcome::Failed => fail_with_rollback(
                state,
                format!("{reason}，且回滚失败，需人工处理（快照 id={snapshot_id}）"),
                "failed",
                "rollback_failed",
            ),
        };
    }
    set_snapshot_status(state, snapshot_id, "written_verified");
    audit(
        state,
        action,
        Some(dev.id),
        client_ip,
        &format!("device={} ip={} snapshot={snapshot_id}", dev.id, dev.ip),
    );
    let mut v = base(true);
    v["changed"] = json!(true);
    v["snapshot_id"] = json!(snapshot_id);
    v["rollback"] = json!("not_needed");
    v
}

enum RollbackOutcome {
    Ok,
    /// 当前值既非本次 replaced 也非 original：已被其它写入修改，
    /// 不覆盖（P1-5），报冲突需人工处理。
    Conflict,
    Failed,
}

/// 回滚（v5.2.1 P1-5）：先重读当前配置——已是 original 视为
/// 已回滚；等于本次 replaced 才写回 original 并回读必检；
/// 其它值（并发新写入）报 Conflict 绝不覆盖；重读失败不盲写，
/// 报 Failed 需人工处理（快照兜底）。
async fn rollback(
    state: &AppState,
    dev: &DeviceRecord,
    original: &str,
    replaced: &str,
) -> RollbackOutcome {
    let current = match read_config(state, dev).await {
        Ok(c) => c,
        Err(_) => return RollbackOutcome::Failed,
    };
    if config_equivalent(&current, original) {
        return RollbackOutcome::Ok;
    }
    if !config_equivalent(&current, replaced) {
        return RollbackOutcome::Conflict;
    }
    if write_config(state, dev, original).await.is_err() {
        return RollbackOutcome::Failed;
    }
    match read_config(state, dev).await {
        Ok(saved) if config_equivalent(&saved, original) => RollbackOutcome::Ok,
        _ => RollbackOutcome::Failed,
    }
}

async fn do_write(
    state: Arc<AppState>,
    client_ip: String,
    body: &Value,
    transform: Transform,
) -> ApiResult<Response> {
    let ids = parse_device_ids(body, "单次批量配置不得超过 64 台")?;
    let preview_id = opt_string(body, "preview_id")?;
    if preview_id.trim().is_empty() {
        return Err(ApiError::bad_request(
            "写入必须带 preview_id（先预览，确认集=执行集）",
        ));
    }
    let stored = consume_preview(&state, preview_id.trim(), &ids, &transform)?;
    let compiled: Option<Arc<regex_shim::CompiledUserRegex>> = match &stored.transform {
        Transform::Regex { pattern, flags, .. } => {
            regex_shim::compile(pattern, flags).ok().map(Arc::new)
        }
        Transform::Preset { .. } => None,
    };
    let (batch_action, detail) = match &stored.transform {
        Transform::Regex { pattern, .. } => (
            "batch_config_write",
            format!(
                "count={} pattern_len={}",
                stored.ids.len(),
                pattern.chars().count()
            ),
        ),
        Transform::Preset { preset } => (
            "batch_config_preset_write",
            format!("count={} preset={preset}", stored.ids.len()),
        ),
    };
    audit(&state, batch_action, None, &client_ip, &detail);

    // 执行集 = 预览快照设备集（顺序同预览），逐台对应 item。
    let targets = load_targets(&state, &stored.ids)?;
    let items: Arc<Vec<PreviewItem>> = Arc::new(stored.items);
    let tr = Arc::new(stored.transform);
    let pid = Arc::new(preview_id.trim().to_string());
    let cip = Arc::new(client_ip);
    let st = state.clone();
    let mut idx = 0usize;
    let indexed: Vec<(usize, Target)> = targets
        .into_iter()
        .map(|t| {
            let i = idx;
            idx += 1;
            (i, t)
        })
        .collect();
    // run_batch 只吃 Target；此处手动并发以携带下标。
    let sem = Arc::new(tokio::sync::Semaphore::new(BATCH_CONCURRENCY));
    let mut handles = Vec::with_capacity(indexed.len());
    for (i, t) in indexed {
        // P1-8：panic 兜底带回真实 id/ip（优先预览 item 的 ip）
        let (tid, tip) = match &t {
            Target::Found(dev) => (dev.id, dev.ip.clone()),
            Target::Missing(id) => (*id, items[i].ip.clone()),
        };
        let sem = sem.clone();
        let st = st.clone();
        let items = items.clone();
        let tr = tr.clone();
        let pid = pid.clone();
        let cip = cip.clone();
        let compiled = compiled.clone();
        handles.push((
            tid,
            tip,
            tokio::spawn(async move {
                let _permit = sem.acquire_owned().await;
                match t {
                    Target::Missing(id) => missing_result(id),
                    Target::Found(dev) => {
                        // v5.1.1：per-device 串行（读-写-核验-回滚全程持锁）
                        let lock = device_write_lock(dev.id);
                        let _guard = lock.lock().await;
                        write_one(&st, &pid, &dev, &items[i], &tr, compiled.as_deref(), &cip).await
                    }
                }
            }),
        ));
    }
    let mut results = Vec::with_capacity(handles.len());
    for (tid, tip, h) in handles {
        results.push(h.await.unwrap_or_else(
            |_| json!({"id": tid, "ip": tip, "ok": false, "error": "批量任务异常"}),
        ));
    }
    Ok(json_ok(json!({"results": results})))
}

async fn config_write(
    State(state): State<Arc<AppState>>,
    ClientIp(client_ip): ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_body(&body)?;
    let transform = parse_regex_transform(&body)?;
    do_write(state, client_ip, &body, transform).await
}

async fn config_preset_write(
    State(state): State<Arc<AppState>>,
    ClientIp(client_ip): ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_body(&body)?;
    let preset = match body.get("preset") {
        None | Some(Value::Null) => "clean_message_templates".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err(ApiError::bad_request("请求体格式错误")),
    };
    do_write(state, client_ip, &body, Transform::Preset { preset }).await
}

// ---------- 转发（batch/forward + batch/enhanced-forward） ----------

const FORWARD_METHODS: &[&str] = &[
    "0", "1", "2", "8", "10", "11", "13", "16", "21", "22", "30", "35", "90", "99",
];

/// URL 校验：非空时须 http/https、含 host、无 userinfo、无空白/控制
/// 字符、≤2048。私网 host 放行（设备转发到内网服务器是合法用途，
/// 本服务不请求该 URL，无 SSRF 出站面）；返回 host 供审计（不记 path）。
fn validate_forward_url(field: &str, url: &str) -> ApiResult<Option<String>> {
    let url = url.trim();
    if url.is_empty() {
        return Ok(None);
    }
    if url.chars().count() > MAX_FIELD_CHARS
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(ApiError::bad_request(format!("{field} 不合法")));
    }
    let parsed =
        reqwest::Url::parse(url).map_err(|_| ApiError::bad_request(format!("{field} 不合法")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(ApiError::bad_request(format!("{field} 仅支持 http/https")));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ApiError::bad_request(format!("{field} 不得包含账号密码")));
    }
    match parsed.host_str() {
        Some(h) if !h.is_empty() => Ok(Some(h.to_string())),
        _ => Err(ApiError::bad_request(format!("{field} 缺少主机名"))),
    }
}

fn check_field_len(field: &str, v: &str) -> ApiResult<()> {
    if v.chars().count() > MAX_FIELD_CHARS {
        return Err(ApiError::bad_request(format!("{field} 过长")));
    }
    Ok(())
}

/// 按原版 _enhanced_forward_task_sync 映射表构造 saveForwardConfig form。
/// 返回 (form, 审计用 URL host 列表)。校验失败 400（请求级，不下发）。
fn build_forward_form(
    body: &Value,
    method: &str,
) -> ApiResult<(Vec<(String, String)>, Vec<String>)> {
    if !FORWARD_METHODS.contains(&method) {
        return Err(ApiError::bad_request(format!(
            "forward_method 不支持：{method}"
        )));
    }
    let get = |k: &str| -> ApiResult<String> {
        let v = opt_string(body, k)?;
        check_field_len(k, &v)?;
        Ok(v)
    };
    let mut form: Vec<(String, String)> = vec![("method".into(), method.to_string())];
    let mut hosts: Vec<String> = Vec::new();
    let mut url_field =
        |form_key: &str, req_key: &str, form: &mut Vec<(String, String)>| -> ApiResult<()> {
            let v = get(req_key)?;
            if let Some(h) = validate_forward_url(req_key, &v)? {
                hosts.push(h);
            }
            form.push((form_key.into(), v));
            Ok(())
        };
    match method {
        "0" => {}
        "1" | "2" => {
            for (fk, rk) in [
                ("BARK_DEVICE_KEY0", "deviceKey0"),
                ("BARK_DEVICE_KEY1", "deviceKey1"),
                ("BARK_DEVICE_KEY2", "deviceKey2"),
            ] {
                form.push((fk.into(), get(rk)?));
            }
        }
        "8" => {
            let port = get("smtpPort")?;
            if !port.trim().is_empty()
                && port
                    .trim()
                    .parse::<u32>()
                    .map(|p| !(1..=65535).contains(&p))
                    .unwrap_or(true)
            {
                return Err(ApiError::bad_request("smtpPort 不合法"));
            }
            for (fk, rk) in [
                ("SMTP_PROVIDER", "smtpProvider"),
                ("SMTP_SERVER", "smtpServer"),
                ("SMTP_PORT", "smtpPort"),
                ("SMTP_ACCOUNT", "smtpAccount"),
                ("SMTP_PASSWORD", "smtpPassword"),
                ("SMTP_FROM_EMAIL", "smtpFromEmail"),
                ("SMTP_TO_EMAIL", "smtpToEmail"),
                ("SMTP_ENCRYPTION", "smtpEncryption"),
            ] {
                form.push((fk.into(), get(rk)?));
            }
        }
        "10" | "11" | "16" => {
            for (fk, rk) in [
                ("WDF_CWH_URL1", "webhookUrl1"),
                ("WDF_CWH_URL2", "webhookUrl2"),
                ("WDF_CWH_URL3", "webhookUrl3"),
            ] {
                url_field(fk, rk, &mut form)?;
            }
        }
        "13" => {
            for (fk, rk) in [
                ("WDF_CWH_URL1", "webhookUrl1"),
                ("WDF_CWH_URL2", "webhookUrl2"),
                ("WDF_CWH_URL3", "webhookUrl3"),
            ] {
                url_field(fk, rk, &mut form)?;
            }
            for (fk, rk) in [
                ("WDF_SIGN_KEY1", "signKey1"),
                ("WDF_SIGN_KEY2", "signKey2"),
                ("WDF_SIGN_KEY3", "signKey3"),
            ] {
                form.push((fk.into(), get(rk)?));
            }
        }
        "21" => form.push(("SCT_SEND_KEY".into(), get("sctSendKey")?)),
        "22" => url_field("SC3_URL", "sc3ApiUrl", &mut form)?,
        "30" => {
            form.push(("PPToken".into(), get("PPToken")?));
            form.push(("PPChannel".into(), get("PPChannel")?));
            url_field("PPWebhook", "PPWebhook", &mut form)?;
            form.push(("PPFriends".into(), get("PPFriends")?));
            form.push(("PPGroupId".into(), get("PPGroupId")?));
        }
        "35" => {
            for k in ["WPappToken", "WPUID", "WPTopicId"] {
                form.push((k.into(), get(k)?));
            }
        }
        "90" => url_field("LYWEB_API_URL", "lyApiUrl", &mut form)?,
        // "99" 基础转发（原版 else 分支，此处白名单后仅剩 99）
        _ => {
            url_field("forwardUrl", "forwardUrl", &mut form)?;
            url_field("notifyUrl", "notifyUrl", &mut form)?;
        }
    }
    Ok((form, hosts))
}

/// v5.1.1（04 转发未确认）：逐台状态。冻结契约 status ∈ ok|failed|unconfirmed，
/// 同时带 ok / unconfirmed 布尔与 http_status（旧 status 整数位改名）。
/// 只有明确成功标记（success=true/1 或整数 code=0）或写后回读匹配才 ok；
/// 空体/HTML/空对象/无成功标记的 JSON = unconfirmed（不计入成功数）；
/// success=false / code!=0 / HTTP 非 200 = failed。
/// 回读不一致定为 unconfirmed（回读源 PROPF 是否存转发字段未真机验证，
/// 不能据此断言保存失败），同样不计入成功数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForwardStatus {
    Ok,
    Failed,
    Unconfirmed,
}
impl ForwardStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            ForwardStatus::Ok => "ok",
            ForwardStatus::Failed => "failed",
            ForwardStatus::Unconfirmed => "unconfirmed",
        }
    }
}

/// 转发保存应答分类（纯函数）。返回 (状态, 失败原因)。
pub fn classify_forward_response(http_status: u16, text: &str) -> (ForwardStatus, Option<String>) {
    if http_status != 200 {
        return (
            ForwardStatus::Failed,
            Some(format!("转发配置失败（HTTP {http_status}）")),
        );
    }
    if !unambiguous_json(text) { return (ForwardStatus::Unconfirmed, None); }
    let Ok(v) = serde_json::from_str::<Value>(text.trim()) else {
        // 空体 / HTML / 非 JSON：无成功证据
        return (ForwardStatus::Unconfirmed, None);
    };
    let Some(obj) = v.as_object() else {
        return (ForwardStatus::Unconfirmed, None);
    };
    if obj.get("success") == Some(&Value::Bool(false)) {
        return (ForwardStatus::Failed, Some("设备返回失败".to_string()));
    }
    if let Some(code) = obj.get("code").and_then(|c| c.as_i64()) {
        if code != 0 {
            return (
                ForwardStatus::Failed,
                Some(format!("设备返回失败（code={code}）")),
            );
        }
        return (ForwardStatus::Ok, None);
    }
    let success = matches!(obj.get("success"), Some(Value::Bool(true)))
        || obj.get("success").and_then(|x| x.as_i64()) == Some(1);
    if success {
        (ForwardStatus::Ok, None)
    } else {
        // 空对象 / 无成功标记：未确认
        (ForwardStatus::Unconfirmed, None)
    }
}

fn forward_result(
    id: i64,
    ip: &str,
    status: ForwardStatus,
    http_status: Option<u16>,
    error: Option<String>,
) -> Value {
    let mut v = json!({
        "id": id, "ip": ip,
        "ok": status == ForwardStatus::Ok,
        "status": status.as_str(),
        "unconfirmed": status == ForwardStatus::Unconfirmed,
    });
    if let Some(hs) = http_status {
        v["http_status"] = json!(hs);
    }
    if let Some(e) = error {
        v["error"] = json!(e);
    }
    v
}

// ---------- v1.2 增强转发预览（确认集=执行集） ----------
//
// 复用 config/WiFi 预览模式：preview_id 快照绑定设备集 + 每台
// instance 身份（instance_id+dev_id/mac/ip，缺失台记 missing）+
// 下发 form 的 payload 哈希，TTL 600s、一次性原子消费。执行接口
// 带 preview_id 时逐项校验（设备集/身份/payload/未过期），任一
// 不符 409 整批拒绝、零下发；v5.2.1 P1-1 起不带 preview_id
// 直接 400（旧脚本直调兼容取消）。预览不下发、不回显密钥：
// 只存哈希，响应只含设备集与过期时间。

#[derive(Clone, PartialEq)]
struct ForwardIdentity {
    id: i64,
    instance_id: String,
    dev_id: String,
    mac: String,
    ip: String,
    port: i64,
    missing: bool,
}

fn capture_forward_identity(dev: &DeviceRecord) -> ForwardIdentity {
    ForwardIdentity {
        id: dev.id,
        instance_id: dev.instance_id.trim().to_string(),
        dev_id: dev.dev_id.trim().to_string(),
        mac: dev.mac.trim().to_ascii_lowercase(),
        ip: dev.ip.trim().to_string(),
        port: dev.port,
        missing: false,
    }
}

fn forward_identity_to_json(i: &ForwardIdentity) -> Value {
    json!({
        "id": i.id, "instance_id": i.instance_id, "dev_id": i.dev_id,
        "mac": i.mac, "ip": i.ip, "port":i.port, "missing": i.missing,
    })
}

fn forward_identity_from_json(v: &Value) -> Option<ForwardIdentity> {
    Some(ForwardIdentity {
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
        ip: v
            .get("ip")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string(),
        port: v.get("port").and_then(Value::as_i64).unwrap_or(0),
        missing: v.get("missing").and_then(|x| x.as_bool()).unwrap_or(false),
    })
}

/// payload 哈希：对实际下发 form（method+字段值）取 SHA-256，
/// 与请求无关字段不影响绑定；密钥只进哈希、不落库明文。
fn forward_payload_hash(method: &str, form: &[(String, String)]) -> String {
    let mut s = format!("method={method}\n");
    for (k, v) in form {
        s.push_str(&format!("{k}={}\n", sha256_hex(v)));
    }
    sha256_hex(&s)
}

/// 身份整批核对：消失/新出现/instance_id/dev_id/mac/ip 任一变化
/// -> Err(该 id)，fail-closed 要求重新预览（与 WiFi 预览同纪律）。
fn verify_forward_identities(state: &AppState, stored: &[ForwardIdentity]) -> Result<(), i64> {
    for want in stored {
        match state.db.get_device(want.id) {
            Ok(Some(dev)) => {
                if want.missing || !confirmed_device(&dev) || capture_forward_identity(&dev) != *want {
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

/// POST /api/devices/batch/enhanced-forward/preview
/// {device_ids, forward_method, ...} -> {preview_id, device_ids,
/// count, expires, ...}。只校验+绑定，不下发。
async fn enhanced_forward_preview(
    State(state): State<Arc<AppState>>,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_body(&body)?;
    let method = match body.get("forward_method") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
        _ => return Err(ApiError::bad_request("forward_method required")),
    };
    let ids = parse_device_ids(&body, "单次批量操作不得超过 64 台")?;
    // 预览即校验 method/URL/字段（与执行同一 build_forward_form）
    let (form, _hosts) = build_forward_form(&body, &method)?;
    let targets = load_targets(&state, &ids)?;
    verify_selection(&targets, expected_instances(&body, &ids, false)?)?;
    let mut identities = Vec::with_capacity(ids.len());
    let mut devices = Vec::with_capacity(ids.len());
    for t in &targets {
        match t {
            Target::Found(dev) => {
                identities.push(capture_forward_identity(dev));
                devices.push(json!({
                    "id": dev.id, "ip": dev.ip, "alias": dev.alias,
                    "devId": dev.dev_id, "missing": false,
                }));
            }
            Target::Missing(id) => {
                identities.push(ForwardIdentity {
                    id: *id,
                    instance_id: String::new(),
                    dev_id: String::new(),
                    mac: String::new(),
                    ip: String::new(),
                    port: 0,
                    missing: true,
                });
                devices.push(json!({
                    "id": id, "ip": "", "alias": "", "devId": "",
                    "missing": true,
                }));
            }
        }
    }
    ensure_tables(&state)?;
    let preview_id = crate::auth::new_token().map_err(|_| ApiError::internal("服务器内部错误"))?;
    let now = now_ts();
    let expires = now + PREVIEW_TTL_SECS;
    {
        let conn = state.db.lock_conn();
        conn.execute(
            "INSERT INTO enhanced_forward_previews(preview_id,created_ts,expires_ts,\
             method,device_ids,identities,payload_hash,consumed) \
             VALUES(?1,?2,?3,?4,?5,?6,?7,0)",
            rusqlite::params![
                preview_id,
                now,
                expires,
                method,
                serde_json::to_string(&ids).unwrap_or_default(),
                serde_json::to_string(
                    &identities
                        .iter()
                        .map(forward_identity_to_json)
                        .collect::<Vec<_>>()
                )
                .unwrap_or_default(),
                forward_payload_hash(&method, &form),
            ],
        )
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    }
    Ok(json_ok(json!({
        "preview_id": preview_id,
        "device_ids": ids,
        "count": ids.len(),
        "expires": expires,
        "expires_ts": expires,
        "method": method,
        "forward_method": method,
        "devices": devices,
    })))
}

/// 执行前消费预览：不存在/过期/已消费/设备集或 payload 不符/
/// 身份变化 -> 409。原子抢占（单条带条件 UPDATE 查行数），
/// 并发消费同一预览只有一个成功；抢占后复核身份关竞态窗口。
/// 返回预览绑定的逐台身份，供执行时锁内逐台复核（P1-2）。
fn consume_enhanced_forward_preview(
    state: &AppState,
    preview_id: &str,
    req_ids: &[i64],
    method: &str,
    form: &[(String, String)],
) -> ApiResult<Vec<ForwardIdentity>> {
    ensure_tables(state)?;
    let conflict = |msg: &str| ApiError::new(StatusCode::CONFLICT, msg.to_string());
    let row = {
        let conn = state.db.lock_conn();
        conn.query_row(
            "SELECT expires_ts,method,device_ids,identities,payload_hash,consumed \
             FROM enhanced_forward_previews WHERE preview_id=?1",
            rusqlite::params![preview_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            },
        )
        .ok()
    };
    let Some((expires, stored_method, ids_json, identities_json, payload_hash, consumed)) = row
    else {
        return Err(conflict("预览快照不存在或已过期，请重新预览"));
    };
    if consumed != 0 || expires < now_ts() {
        return Err(conflict("预览快照不存在或已过期，请重新预览"));
    }
    let ids: Vec<i64> = serde_json::from_str(&ids_json).unwrap_or_default();
    let mut a = ids.clone();
    let mut b = req_ids.to_vec();
    a.sort_unstable();
    b.sort_unstable();
    if a != b {
        return Err(conflict("设备集与预览不一致，请重新预览"));
    }
    if stored_method != method || payload_hash != forward_payload_hash(method, form) {
        return Err(conflict("转发参数与预览不一致，请重新预览"));
    }
    let identities: Vec<ForwardIdentity> = serde_json::from_str::<Vec<Value>>(&identities_json)
        .unwrap_or_default()
        .iter()
        .filter_map(forward_identity_from_json)
        .collect();
    if identities.len() != ids.len() {
        return Err(conflict("预览快照损坏，请重新预览"));
    }
    if verify_forward_identities(state, &identities).is_err() {
        return Err(conflict("设备身份已变化，请重新预览"));
    }
    // 原子消费：并发只有一个抢占成功
    let claimed = {
        let conn = state.db.lock_conn();
        conn.execute(
            "UPDATE enhanced_forward_previews SET consumed=1 \
             WHERE preview_id=?1 AND consumed=0 AND expires_ts>=?2",
            rusqlite::params![preview_id, now_ts()],
        )
        .map_err(|_| ApiError::internal("服务器内部错误"))?
    };
    if claimed != 1 {
        return Err(conflict("预览快照不存在或已过期，请重新预览"));
    }
    // 抢占后复核：核对与抢占之间身份被替换同样拒绝（预览已烧毁，
    // fail-closed 要求重新预览，绝不按旧确认集下发到新设备）。
    if verify_forward_identities(state, &identities).is_err() {
        return Err(conflict("设备身份已变化，请重新预览"));
    }
    Ok(identities)
}

/// A verified write must include every requested exact top-level field
/// (including method and empty values), and differ from a complete baseline.
/// We only know the form field mapping; unknown firmware layout is not proof.
enum ReadbackVerdict {
    Verified,
    AlreadyAtTarget,
    Mismatch,
    NoFields,
}

fn forward_fields(config: &str, form: &[(String, String)]) -> Option<Vec<String>> {
    let fields = config_main_json(config)?;
    form.iter().map(|(key, _)| {
        match fields.get(key)? {
            Value::String(s) => Some(s.clone()),
            // Known form values may be scalar numeric fields (method, port).
            // Never treat null/missing as a successfully cleared empty string.
            Value::Number(n) if matches!(key.as_str(), "method" | "SMTP_PORT") => Some(n.to_string()),
            _ => None,
        }
    }).collect()
}

fn forward_readback_verdict(
    baseline: Option<&str>,
    after: &str,
    form: &[(String, String)],
) -> ReadbackVerdict {
    let Some(after_values) = forward_fields(after, form) else {
        return ReadbackVerdict::NoFields;
    };
    let target: Vec<String> = form.iter().map(|(_, value)| value.clone()).collect();
    if after_values != target {
        return ReadbackVerdict::Mismatch;
    }
    let Some(base_values) = baseline.and_then(|cfg| forward_fields(cfg, form)) else {
        return ReadbackVerdict::NoFields;
    };
    if base_values == target {
        return ReadbackVerdict::AlreadyAtTarget;
    }
    ReadbackVerdict::Verified
}

/// v5.2.1 P1-1 确认门契约（前端 D 路同步）：
/// - 增强转发（enhanced=true）：必须带 preview_id（先调
///   enhanced-forward/preview），无 preview_id -> 400 零下发；
/// - 普通转发（enhanced=false）：必须带 confirm:true，
///   无 confirm -> 400 零下发。preview_id 对普通转发无效。
async fn do_forward(
    state: Arc<AppState>,
    client_ip: String,
    body: &Value,
    method: &str,
    action: &str,
    enhanced: bool,
) -> ApiResult<Response> {
    let ids = parse_device_ids(body, "单次批量操作不得超过 64 台")?;
    // 确认门先于任何设备请求（400 且设备零请求）
    let preview_id = opt_string(body, "preview_id")?;
    if enhanced && preview_id.trim().is_empty() {
        return Err(ApiError::bad_request(
            "增强转发必须带 preview_id（先预览确认，确认集=执行集）",
        ));
    }
    if !enhanced && body.get("confirm") != Some(&Value::Bool(true)) {
        return Err(ApiError::bad_request("普通转发必须带 confirm:true 强确认"));
    }
    let (form, hosts) = build_forward_form(body, method)?;
    // 增强转发：消费预览并拿回绑定身份，逐台锁内复核（P1-2）；
    // 普通转发：以执行集快照身份为期望，锁内复核防替换。
    let preview_identities: Option<Arc<Vec<ForwardIdentity>>> = if enhanced {
        Some(Arc::new(consume_enhanced_forward_preview(
            &state,
            preview_id.trim(),
            &ids,
            method,
            &form,
        )?))
    } else {
        None
    };
    audit(
        &state,
        action,
        None,
        &client_ip,
        &format!(
            "count={} method={method} hosts={}",
            ids.len(),
            hosts.join(",")
        ),
    );
    let targets = load_targets(&state, &ids)?;
    if !enhanced {
        verify_selection(&targets, expected_instances(body, &ids, true)?)?;
    }
    let st = state.clone();
    let form = Arc::new(form);
    let results = run_batch(targets, move |t| {
        let st = st.clone();
        let form = form.clone();
        let preview_identities = preview_identities.clone();
        async move {
            match t {
                Target::Missing(id) => forward_result(
                    id,
                    "",
                    ForwardStatus::Failed,
                    None,
                    Some("设备不存在".to_string()),
                ),
                Target::Found(dev) => {
                    // 与配置写入/扫描/删除共用 per-device 串行锁
                    let lock = device_write_lock(dev.id);
                    let _guard = lock.lock().await;
                    // P1-2：锁内重读并复核身份（预览绑定或快照），
                    // 核对后被替换/删除不下发；用新鲜行下发。
                    let expected = preview_identities
                        .as_ref()
                        .and_then(|v| v.iter().find(|i| i.id == dev.id).cloned())
                        .unwrap_or_else(|| capture_forward_identity(&dev));
                    let fresh = match st.db.get_device(dev.id) {
                        Ok(Some(d))
                            if !expected.missing
                                && confirmed_device(&d)
                                && capture_forward_identity(&d) == expected =>
                        {
                            d
                        }
                        _ => {
                            return forward_result(
                                dev.id,
                                &dev.ip,
                                ForwardStatus::Failed,
                                None,
                                Some("设备身份已变化，已跳过，请重新预览".to_string()),
                            );
                        }
                    };
                    let dev = &fresh;
                    if let Err(e) = probe_device(&st, dev).await {
                        return forward_result(
                            dev.id,
                            &dev.ip,
                            ForwardStatus::Failed,
                            None,
                            Some(e.msg),
                        );
                    }
                    // P1-3：保存前读基线配置（失败不阻断下发，
                    // 但回读将无法确认 -> unconfirmed，不假成功）
                    let baseline = match read_config(&st, dev).await {
                        Ok(config) => Some(config),
                        Err(e) if e.physical_error => return forward_result(
                            dev.id, &dev.ip, ForwardStatus::Failed, None, Some(e.msg),
                        ),
                        Err(_) => None,
                    };
                    let verified_identity = match crate::devices::verify_physical_target(&st, dev).await {
                        Ok(verified) => verified,
                        Err(e) => return forward_result(
                            dev.id, &dev.ip, ForwardStatus::Failed, None, Some(e.detail),
                        ),
                    };
                    let body = form_body(&form);
                    match digest_request(&st, dev, "POST", "/saveForwardConfig", Some(body), 5)
                        .await
                    {
                        Ok((http_status, text)) => {
                            if check_write_response_identity(&st, dev, &text).is_err() {
                                return forward_result(dev.id, &dev.ip, ForwardStatus::Unconfirmed,
                                    Some(http_status), Some("转发下发后设备身份冲突，结果未知，请人工核查".into()));
                            }
                            let (status, err) = classify_forward_response(http_status, &text);
                            match status {
                                ForwardStatus::Ok => {
                                    // Explicit firmware acknowledgement is not readback
                                    // verification. If a known complete configuration
                                    // contradicts it, report unconfirmed instead.
                                    let saved = read_config(&st, dev).await;
                                    if let Err(e) = &saved {
                                        if e.physical_error {
                                            return forward_result(
                                                dev.id, &dev.ip, ForwardStatus::Unconfirmed,
                                                Some(http_status), Some("设备已受理，但回读时设备身份或状态无法核实".to_string()),
                                            );
                                        }
                                    }
                                    let verdict = saved.as_ref().ok().map(|cfg| {
                                        forward_readback_verdict(baseline.as_deref(), cfg, &form)
                                    });
                                    let mut v = match verdict {
                                        Some(ReadbackVerdict::Mismatch) => forward_result(
                                            dev.id, &dev.ip, ForwardStatus::Unconfirmed,
                                            Some(http_status), Some("设备已受理，但回读配置与目标不一致".to_string()),
                                        ),
                                        _ => {
                                            let mut result = forward_result(dev.id, &dev.ip, status, Some(http_status), None);
                                            if matches!(verdict, Some(ReadbackVerdict::Verified)) {
                                                result["verified"] = json!("readback");
                                            } else {
                                                result["confirmation"] = json!("device_response");
                                            }
                                            result
                                        }
                                    };
                                    v["physical_identity_verified"] = json!(verified_identity);
                                    v
                                }
                                ForwardStatus::Failed => {
                                    forward_result(dev.id, &dev.ip, status, Some(http_status), err)
                                }
                                ForwardStatus::Unconfirmed => {
                                    // 写后回读：字段精确值 + 基线差异判定
                                    // （forward_readback_verdict），不用子串。
                                    let verdict = match read_config(&st, dev).await {
                                        Ok(cfg) => forward_readback_verdict(
                                            baseline.as_deref(),
                                            &cfg,
                                            &form,
                                        ),
                                        Err(_) => ReadbackVerdict::Mismatch,
                                    };
                                    match verdict {
                                        ReadbackVerdict::Verified => {
                                            let mut v = forward_result(
                                                dev.id,
                                                &dev.ip,
                                                ForwardStatus::Ok,
                                                Some(http_status),
                                                None,
                                            );
                                            v["verified"] = json!("readback");
                                            v["physical_identity_verified"] = json!(verified_identity);
                                            v
                                        }
                                        ReadbackVerdict::AlreadyAtTarget => forward_result(
                                            dev.id,
                                            &dev.ip,
                                            ForwardStatus::Unconfirmed,
                                            Some(http_status),
                                            Some(
                                                "设备应答无明确成功标记；回读值与目标一致但保存前已是该值，无法确认本次保存"
                                                    .to_string(),
                                            ),
                                        ),
                                        ReadbackVerdict::NoFields => forward_result(
                                            dev.id,
                                            &dev.ip,
                                            ForwardStatus::Unconfirmed,
                                            Some(http_status),
                                            Some(
                                                "设备应答无明确成功标记；基线或回读数据无完整可回读字段，无法确认是否保存"
                                                    .to_string(),
                                            ),
                                        ),
                                        ReadbackVerdict::Mismatch => forward_result(
                                            dev.id,
                                            &dev.ip,
                                            ForwardStatus::Unconfirmed,
                                            Some(http_status),
                                            Some(
                                                "设备应答无明确成功标记，回读未确认是否保存"
                                                    .to_string(),
                                            ),
                                        ),
                                    }
                                }
                            }
                        }
                        Err(e) => forward_result(
                            dev.id,
                            &dev.ip,
                            ForwardStatus::Failed,
                            None,
                            Some(e.msg),
                        ),
                    }
                }
            }
        }
    })
    .await;
    let success_count = results
        .iter()
        .filter(|r| r["status"] == json!("ok"))
        .count();
    let unconfirmed_count = results
        .iter()
        .filter(|r| r["status"] == json!("unconfirmed"))
        .count();
    let total = results.len();
    Ok(json_ok(json!({
        "ok": success_count == total,
        "results": results,
        "success_count": success_count,
        "failure_count": total - success_count - unconfirmed_count,
        "unconfirmed_count": unconfirmed_count,
    })))
}

async fn batch_forward(
    State(state): State<Arc<AppState>>,
    ClientIp(client_ip): ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_body(&body)?;
    // 原版等价 forward_method="99"（FORWARD_METHOD_BASIC）。
    do_forward(state, client_ip, &body, "99", "batch_forward", false).await
}

async fn batch_enhanced_forward(
    State(state): State<Arc<AppState>>,
    ClientIp(client_ip): ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let body = parse_body(&body)?;
    let method = match body.get("forward_method") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
        _ => return Err(ApiError::bad_request("forward_method required")),
    };
    do_forward(
        state,
        client_ip,
        &body,
        &method,
        "batch_enhanced_forward",
        true,
    )
    .await
}

// Backup versions contain full configuration in SQLite, never in list/restore responses.
fn snapshot_binding(dev: &DeviceRecord) -> String {
    sha256_hex(&json!([dev.instance_id, dev.dev_id, dev.mac.to_ascii_lowercase()]).to_string())
}

fn backup_id(body: &Value, field: &str) -> ApiResult<i64> {
    body[field].as_i64().filter(|id| *id > 0)
        .ok_or_else(|| ApiError::bad_request("请选择设备或配置版本"))
}

fn backup_device(state: &AppState, id: i64, body: &Value) -> ApiResult<DeviceRecord> {
    let expected = body.get("expected_instance_id").and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("expected_instance_id required"))?;
    let dev = state.db.get_device(id).map_err(|_| ApiError::internal("查询设备失败"))?
        .ok_or_else(|| ApiError::new(StatusCode::CONFLICT, "设备已不存在，请重新选择"))?;
    if dev.instance_id != expected {
        return Err(ApiError::new(StatusCode::CONFLICT, "设备身份已变化，请重新选择"));
    }
    Ok(dev)
}

fn confirmed_device(dev: &DeviceRecord) -> bool {
    !dev.instance_id.trim().is_empty() && !dev.identity_unconfirmed
}

async fn backup_list(State(state): State<Arc<AppState>>, body: Bytes) -> ApiResult<Response> {
    let body = parse_body(&body)?;
    let id = backup_id(&body, "device_id")?;
    let before = match body.get("before") {
        None => i64::MAX,
        Some(value) => value.as_i64().filter(|id| *id > 0)
            .ok_or_else(|| ApiError::bad_request("备份分页游标必须为正整数"))?,
    };
    ensure_tables(&state)?;
    let lock = device_write_lock(id);
    let _guard = lock.lock().await;
    let dev = backup_device(&state, id, &body)?;
    let binding = snapshot_binding(&dev);
    let err = |_| ApiError::internal("读取配置版本失败");
    let conn = state.db.lock_conn();
    let mut stmt = conn.prepare(
        "SELECT id,ts,status,binding,CASE WHEN preview_id='manual' THEN 'manual'
         WHEN preview_id LIKE 'restore:%' THEN 'restore' ELSE 'write' END,
         original_config,original_hash
         FROM config_snapshots WHERE device_id=?1 AND id<?2 ORDER BY id DESC LIMIT 21"
    ).map_err(err)?;
    let mut rows = stmt.query_map([id,before], |r| {
        let matches = r.get::<_,String>(3)? == binding;
        let config = r.get_ref(5)?.as_str().ok();
        let hash = r.get_ref(6)?.as_str().ok();
        let valid = config.zip(hash).is_some_and(|(cfg, expected)| {
            sha256_hex(cfg) == expected && validate_config_content(cfg,cfg).is_none()
        });
        Ok(json!({"id":r.get::<_,i64>(0)?, "ts":r.get::<_,i64>(1)?,
            "status":r.get::<_,String>(2)?, "kind":r.get::<_,String>(4)?,
            "restorable":matches && valid && confirmed_device(&dev)}))
    }).map_err(err)?.collect::<Result<Vec<_>,_>>().map_err(err)?;
    let more = rows.len()>20;
    rows.truncate(20);
    Ok(json_ok(json!({"ok":true,"items":rows,"more":more,"confirmed":confirmed_device(&dev)})))
}

async fn live_backup_config(state:&AppState, dev:&DeviceRecord) -> ApiResult<String> {
    if !confirmed_device(dev) {
        return Err(ApiError::new(StatusCode::CONFLICT,"设备身份待确认"));
    }
    let current = read_config(state,dev).await
        .map_err(|e| if e.physical_error {
            ApiError::new(StatusCode::CONFLICT, e.msg)
        } else { ApiError::new(StatusCode::BAD_GATEWAY,"读取设备配置失败") })?;
    if config_main_json(&current).is_none() || validate_config_content(&current,&current).is_some() {
        return Err(ApiError::new(StatusCode::CONFLICT,"设备配置格式不完整，操作已停止"));
    }
    Ok(current)
}

async fn backup_create(
    State(state): State<Arc<AppState>>, ClientIp(ip): ClientIp, body: Bytes,
) -> ApiResult<Response> {
    let body = parse_body(&body)?;
    let id = backup_id(&body, "device_id")?;
    ensure_tables(&state)?;
    let lock = device_write_lock(id);
    let _guard = lock.lock().await;
    let dev = backup_device(&state,id,&body)?;
    let current = live_backup_config(&state,&dev).await?;
    let sid = insert_snapshot(&state,"manual",&dev,&current,"")
        .map_err(|_| ApiError::internal("保存备份失败"))?;
    audit(&state,"config_backup",Some(id),&ip,&format!("snapshot={sid}"));
    Ok(json_ok(json!({"ok":true,"snapshot_id":sid})))
}

async fn backup_compare(
    State(state): State<Arc<AppState>>, ClientIp(ip): ClientIp, body: Bytes,
) -> ApiResult<Response> {
    backup_action(state, ip, body, true).await
}

async fn backup_restore(
    State(state): State<Arc<AppState>>, ClientIp(ip): ClientIp, body: Bytes,
) -> ApiResult<Response> {
    backup_action(state, ip, body, false).await
}

// Return only top-level field names, never values or template bodies.
fn snapshot_diff(current: &str, target: &str, revision: &str) -> ApiResult<Response> {
    let invalid = || ApiError::new(StatusCode::CONFLICT, "配置格式错误，无法比较");
    let from = config_main_json(current).ok_or_else(invalid)?;
    let to = config_main_json(target).ok_or_else(invalid)?;
    let added: Vec<_> = to.keys().filter(|k| !from.contains_key(*k)).collect();
    let removed: Vec<_> = from.keys().filter(|k| !to.contains_key(*k)).collect();
    let modified: Vec<_> = to.keys().filter(|k| from.contains_key(*k) && from.get(*k) != to.get(*k)).collect();
    let templates = match (current.split_once(SEPARATOR),target.split_once(SEPARATOR)) {
        (Some(_),None) => "removed",
        (None,Some(_)) => "added",
        (Some((_,a)),Some((_,b))) if a.trim()!=b.trim() => "modified",
        _ => "same",
    };
    Ok(json_ok(json!({"ok":true,"revision":revision,"changed":!config_equivalent(current,target),
        "added":added,"removed":removed,"modified":modified,"templates":templates})))
}

async fn backup_action(
    state: Arc<AppState>, ip: String, body: Bytes, compare: bool,
) -> ApiResult<Response> {
    let body = parse_body(&body)?;
    let id = backup_id(&body,"device_id")?;
    let sid = backup_id(&body,"snapshot_id")?;
    if !compare && body["confirm"] != true {
        return Err(ApiError::bad_request("请确认覆盖当前配置"));
    }
    ensure_tables(&state)?;
    let lock = device_write_lock(id);
    let _guard = lock.lock().await;
    let dev = backup_device(&state,id,&body)?;
    let (target,hash,binding): (String,String,String) = {
        let conn = state.db.lock_conn();
        conn.query_row("SELECT original_config,original_hash,binding FROM config_snapshots
            WHERE id=?1 AND device_id=?2", [sid,id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))
            .map_err(|_| ApiError::not_found("找不到该设备的配置版本"))?
    };
    if !confirmed_device(&dev) || binding != snapshot_binding(&dev) {
        return Err(ApiError::new(StatusCode::CONFLICT,"无法核实原设备身份，已阻止恢复"));
    }
    if hash != sha256_hex(&target) || config_main_json(&target).is_none() {
        return Err(ApiError::new(StatusCode::CONFLICT,"备份内容校验失败"));
    }
    let current = live_backup_config(&state,&dev).await?;
    if let Some(reason) = validate_config_content(&target,&target) {
        return Err(ApiError::new(StatusCode::CONFLICT,reason));
    }
    let revision = sha256_hex(&format!("{binding}:{sid}:{hash}:{current}"));
    if compare {
        return snapshot_diff(&current, &target, &revision);
    }
    // The 5.4 client can still confirm a full snapshot without a comparison.
    if let Some(expected) = body.get("revision") {
        if expected.as_str() != Some(revision.as_str()) {
            return Err(ApiError::new(StatusCode::CONFLICT, "配置已变更，请重新比较后再恢复"));
        }
    }
    if config_equivalent(&current,&target) {
        return Ok(json_ok(json!({"ok":true,"changed":false})));
    }
    audit(&state,"config_restore_start",Some(id),&ip,&format!("source_snapshot={sid}"));
    let result = commit_version(&state,&format!("restore:{sid}"),&dev,current,target,"config_restore",&ip).await;
    if result["ok"] != true {
        let reason = match result["rollback"].as_str() {
            Some("ok") => "恢复未通过，已回滚至恢复前的配置",
            Some("conflict") => "回滚冲突，未覆盖其他修改，请人工核查设备",
            Some(_) => "回滚失败，请人工核查设备",
            None => result["error"].as_str().unwrap_or("恢复前校验或备份失败，未写入设备"),
        };
        audit(&state,"config_restore_failed",Some(id),&ip,reason);
        return Ok((StatusCode::BAD_GATEWAY, Json(json!({
            "ok":false, "detail":reason, "rollback":result["rollback"],
            "snapshot_id":result["snapshot_id"], "rolled_back":result["rolled_back"]
        }))).into_response());
    }
    Ok(json_ok(result))
}
