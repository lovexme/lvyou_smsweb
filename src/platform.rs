//! 阶段2 D路：平台与契约（审计 / 限流原子化 / metrics）。
//!
//! 协调者预接线冻结签名（不得改）：
//! - `record_audit(state, action, device_id, client_ip, detail)`
//! - `rate_check_and_add(state, scope, key, limit, period_secs)`
//!   -> `Result<bool, String>`（Err 时调用方必须 fail-closed）。
//!
//! 路由（本模块 `router()`，lib.rs 已 merge，全局鉴权中间件覆盖）：
//! - `GET /api/audit`：审计查询（需登录；分页上限 200；action/device_id
//!   过滤）。原版无此 API（审计只落文件，`backend/audit.py`），属阶段2
//!   新增只读面，detail 入库前已脱敏、此处直接返回。
//! - `GET /metrics`：Prometheus 文本。原版形态（`backend/main.py:436-501`）：
//!   `BMMETRICS_TOKEN` 未设时不注册；设了须 `Authorization: Bearer <token>`
//!   常量时间比较，缺失/错误 401 文案与原版逐字一致。**不支持 query
//!   token**：原版亦不支持，且 query 会进访问日志/浏览器历史泄漏。
//!   本实现路由恒注册、handler 内按配置决定 404/401/200——因 lib.rs
//!   中间件对非 `/api/*` 路径放行，未设 token 时未登录访问得 404
//!   （原版未登录 401、登录后 404；差异仅在未登录状态码，不泄漏数据，
//!   见阶段2 D路报告「刻意偏离」）。
//!
//! 审计 user 取值策略：冻结签名无请求上下文参数。本系统为单共享账号
//! （仅密码登录由服务端取 `config.ui_user`，旧客户端显式 username 仍需匹配），
//! 故 `record_audit` 记 `ui_user` 即真实操作者，非占位。登录失败/被限流
//! 等「尝试者可能不是 ui_user」的事件走 `record_audit_as` 显式传尝试
//! 用户名（对齐原版 `auth.py:100-118` 的 audit user 语义）。中间件另把
//! `RequestAuditContext{username, client_ip}` 注入 request extensions，
//! 后续 handler 可取真实会话用户名后调 `record_audit_as`（A/B/C 不依赖）。
//! 存量行（阶段1 device_routes 经 db.insert_audit 直写、user 为空）在
//! 查询时以 ui_user 回填展示——单用户语义下必然是该用户所为，不改库。
//!
//! 审计轮转竞态：原版双 uvicorn 进程共享同一 RotatingFileHandler 文件，
//! 轮转（rename+重开）跨进程无锁可丢/交错。本实现单进程 + SQLite
//! （WAL，单连接 Mutex 串行写），天然规避；代价是无 audit.log 文件
//! 形态，`BMAUDITLOG*` env 未实现（文件日志需求标注未做，见报告）。
//! 审计表无自动轮转/清理，长期运行需运维侧归档（未做，见报告）。

use crate::auth;
use crate::db::now_ts;
use crate::devices::{redact_sensitive_text, ONLINE_WINDOW_SECS};
use crate::error::{ApiError, ApiResult};
use crate::AppState;
use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

/// 中间件注入的审计上下文（routes::auth_middleware 写入 extensions）。
/// 公开路径 username 为空串；鉴权通过后为会话用户名。
#[derive(Clone, Debug, Default)]
pub struct RequestAuditContext {
    pub username: String,
    pub client_ip: String,
}

impl RequestAuditContext {
    pub fn from_connect_info(username: String, addr: Option<&ConnectInfo<SocketAddr>>) -> Self {
        RequestAuditContext {
            username,
            client_ip: addr
                .map(|ConnectInfo(a)| a.ip().to_string())
                .unwrap_or_default(),
        }
    }
}

// ---------- 进程级计数（metrics；原版为进程内 Counter，语义一致） ----------

static HTTP_REQUESTS_TOTAL: AtomicU64 = AtomicU64::new(0);
static LOGIN_FAIL_BAD_CREDENTIALS: AtomicU64 = AtomicU64::new(0);
static LOGIN_FAIL_RATE_LIMITED_IP: AtomicU64 = AtomicU64::new(0);
static LOGIN_FAIL_RATE_LIMITED_USER: AtomicU64 = AtomicU64::new(0);
static PROCESS_START: OnceLock<Instant> = OnceLock::new();

/// 请求计数（中间件调用；排除 /metrics 与 /api/health，对齐原版
/// instrumentator excluded_handlers）。无 label：原版按 handler/method/
/// status 分组，本实现只给总量，面板需用 sum 聚合（见报告）。
pub fn note_http_request(path: &str) {
    if path != "/metrics" && path != "/api/health" {
        HTTP_REQUESTS_TOTAL.fetch_add(1, Ordering::Relaxed);
    }
}

/// 登录失败计数，reason 取值对齐原版 label：
/// bad_credentials / rate_limited_ip / rate_limited_user。
pub fn note_login_failure(reason: &str) {
    let counter = match reason {
        "rate_limited_ip" => &LOGIN_FAIL_RATE_LIMITED_IP,
        "rate_limited_user" => &LOGIN_FAIL_RATE_LIMITED_USER,
        _ => &LOGIN_FAIL_BAD_CREDENTIALS,
    };
    counter.fetch_add(1, Ordering::Relaxed);
}

fn uptime_seconds() -> u64 {
    PROCESS_START.get_or_init(Instant::now).elapsed().as_secs()
}

// ---------- 审计 ----------

/// 统一经由 [`crate::db::Db::lock_conn`] 获取单连接 SQLite 互斥锁
/// （含毒化清除与残留事务回滚恢复，避免整站永久 500）。
fn lock_db(state: &AppState) -> std::sync::MutexGuard<'_, Connection> {
    state.db.lock_conn()
}

/// audit_log 幂等迁移：补 user 列（阶段1建表无此列）+ action 索引。
/// 调用方须已持 DB 锁，进程内无竞态；duplicate column 容错兼容
/// 双进程/旧库并发打开的极端情况。兼容旧 DB：只加列不改存量行。
fn ensure_audit_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS audit_log (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             ts INTEGER NOT NULL,
             action VARCHAR(64) NOT NULL,
             device_id INTEGER,
             ip VARCHAR(64) DEFAULT '',
             detail TEXT DEFAULT '',
             user VARCHAR(64) DEFAULT ''
         );",
    )
    .map_err(|e| e.to_string())?;
    let has_user: bool = conn
        .prepare("PRAGMA table_info(audit_log)")
        .and_then(|mut stmt| {
            let cols = stmt.query_map([], |r| r.get::<_, String>(1))?;
            let mut found = false;
            for c in cols {
                if c? == "user" {
                    found = true;
                }
            }
            Ok(found)
        })
        .map_err(|e| e.to_string())?;
    if !has_user {
        match conn.execute(
            "ALTER TABLE audit_log ADD COLUMN user VARCHAR(64) DEFAULT ''",
            [],
        ) {
            Ok(_) => {}
            Err(e) if e.to_string().contains("duplicate column") => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    conn.execute_batch("CREATE INDEX IF NOT EXISTS idx_audit_action_id ON audit_log(action, id);")
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// 写审计（冻结签名）。detail 调用方必须已脱敏（不记密码/token/短信
/// 内容/配置密钥）；此处再做 redact + 512 字符截断兜底。
/// user 记 ui_user（单共享账号语义，见模块头）；client_ip 由调用方
/// 传入（中间件上下文/ConnectInfo），传空串则如实存空串不编造。
/// 写入失败不阻断业务（审计不可用不应拖垮写操作），但 eprintln
/// 暴露（只含 action 与 DB 错误，不含 detail/ip/凭据），不静默吞。
pub fn record_audit(
    state: &AppState,
    action: &str,
    device_id: Option<i64>,
    client_ip: &str,
    detail: &str,
) {
    record_audit_as(
        state,
        &state.config.ui_user,
        action,
        device_id,
        client_ip,
        detail,
    );
}

/// 同 `record_audit`，但显式指定操作者（登录失败记尝试用户名等）。
pub fn record_audit_as(
    state: &AppState,
    user: &str,
    action: &str,
    device_id: Option<i64>,
    client_ip: &str,
    detail: &str,
) {
    if let Err(e) = insert_audit(state, user, action, device_id, client_ip, detail) {
        eprintln!(
            "audit write failed action={}: {e}",
            truncate_chars(&redact_sensitive_text(action), 64)
        );
    }
}

fn insert_audit(
    state: &AppState,
    user: &str,
    action: &str,
    device_id: Option<i64>,
    client_ip: &str,
    detail: &str,
) -> Result<(), String> {
    let conn = lock_db(state);
    ensure_audit_schema(&conn)?;
    let detail = truncate_chars(&redact_sensitive_text(detail), 512);
    let now = now_ts();
    // The rate-limited endpoint is unauthenticated. Retain an audit sample
    // per block reason per minute, not a disk row per rejected HTTP request.
    // note_login_failure still counts every rejection in metrics. Scope is
    // global rather than keyed by attacker-controlled user/IP cardinality.
    if action == "login_blocked" {
        let recent: Option<i64> = conn.query_row(
            "SELECT ts FROM audit_log WHERE action='login_blocked' AND detail=?1 ORDER BY id DESC LIMIT 1",
            [&detail],
            |row| row.get(0),
        ).optional().map_err(|e| e.to_string())?;
        if recent.is_some_and(|ts| now.saturating_sub(ts) < 60) {
            return Ok(());
        }
    }
    conn.execute(
        "INSERT INTO audit_log(ts,action,device_id,ip,detail,user) VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            now,
            truncate_chars(action, 64),
            device_id,
            truncate_chars(client_ip.trim(), 64),
            detail,
            truncate_chars(user.trim(), 64),
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

// ---------- 限流（原子） ----------

/// 限流检查并计数（冻结签名）：Ok(true)=放行并已计数，
/// Ok(false)=超限拒绝（不计数），Err=DB 异常（调用方必须
/// fail-closed 返回 500/503，不得放行）。
///
/// 原子性：单连接 Mutex + `BEGIN IMMEDIATE` 单事务内
/// 清理过期→计数→插入，修原版 count/add 两事务并发穿透
/// （contract F-15）。过期清理：同 scope 全部 key 的过期行一并删
/// （索引 scope 前缀，成本与过期行数成正比），安静 key 不留残行；
/// 不跨 scope 清理，避免误删更长窗口 scope 的有效计数。
/// limit<=0 恒拒绝不计数；period_secs<=0 视为调用方错误 Err
/// （fail-closed），不静默钳制改义。
pub fn rate_check_and_add(
    state: &AppState,
    scope: &str,
    key: &str,
    limit: i64,
    period_secs: i64,
) -> Result<bool, String> {
    if period_secs <= 0 {
        return Err(format!("rate period_secs 必须为正: {period_secs}"));
    }
    if limit <= 0 {
        return Ok(false);
    }
    let mut conn = lock_db(state);
    let cutoff = now_ts() - period_secs;
    // 使用 rusqlite RAII 事务（BEGIN IMMEDIATE）：任何错误路径（含
    // tx.commit() 失败）均在 Transaction Drop 时自动 ROLLBACK，避免
    // 全局单连接残留未关闭事务。
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM rate_events WHERE scope=?1 AND ts<?2",
        params![scope, cutoff],
    )
    .map_err(|e| e.to_string())?;
    let count: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM rate_events WHERE scope=?1 AND rkey=?2",
            params![scope, key],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let allowed = if count >= limit {
        false
    } else {
        tx.execute(
            "INSERT INTO rate_events(scope,rkey,ts) VALUES(?1,?2,?3)",
            params![scope, key, now_ts()],
        )
        .map_err(|e| e.to_string())?;
        true
    };
    tx.commit().map_err(|e| e.to_string())?;
    Ok(allowed)
}

/// 释放一次限流计数（删该 scope/key 最新一行，单条 SQL 原子）。
/// 供「预留—成功释放」语义使用（login 只计失败：先原子预留防
/// 并发穿透，成功后释放 IP 维度预留）。返回是否删到行。
/// 注意：删的是最新行而非物理上的预留行；并发交错时净计数仍
/// 正确（每次成功 -1、每次失败保留 1），仅窗口边界时刻微移。
pub fn rate_release_one(state: &AppState, scope: &str, key: &str) -> Result<bool, String> {
    let conn = lock_db(state);
    let n = conn
        .execute(
            "DELETE FROM rate_events WHERE id = \
             (SELECT MAX(id) FROM rate_events WHERE scope=?1 AND rkey=?2)",
            params![scope, key],
        )
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

// ---------- 路由 ----------

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/audit", get(list_audit))
        .route("/metrics", get(metrics))
}

/// query 串极简解析（percent 解码 + '+'→空格），避免 Query extractor
/// 拒绝时返回非 JSON 错误形状。action 等过滤值本身为内部常量形态。
fn parse_query(uri: &Uri) -> Vec<(String, String)> {
    let Some(q) = uri.query() else {
        return Vec::new();
    };
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn query_get<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// GET /api/audit?page=&page_size=&action=&device_id=
/// 全局中间件鉴权（未登录 401）；只读 GET 无 CSRF。
/// 分页信封对齐设备列表 {items,total,page,page_size,pages}；
/// page_size 上限 200 防一次拉全表；新→旧排序。
async fn list_audit(State(state): State<Arc<AppState>>, uri: Uri) -> ApiResult<Response> {
    let pairs = parse_query(&uri);
    let parse_i64 = |key: &str| -> ApiResult<Option<i64>> {
        match query_get(&pairs, key) {
            None => Ok(None),
            Some(v) => v
                .trim()
                .parse::<i64>()
                .map(Some)
                .map_err(|_| ApiError::bad_request("请求参数不合法")),
        }
    };
    let page = parse_i64("page")?.unwrap_or(1).max(1);
    let page_size = parse_i64("page_size")?.unwrap_or(50).clamp(1, 200);
    let action = query_get(&pairs, "action")
        .map(|v| truncate_chars(v.trim(), 64))
        .filter(|v| !v.is_empty());
    let device_id = match parse_i64("device_id")? {
        Some(v) => Some(v),
        None => parse_i64("deviceId")?,
    };

    let conn = lock_db(&state);
    ensure_audit_schema(&conn).map_err(|_| ApiError::internal("服务器内部错误"))?;

    let mut where_sql = String::from(" WHERE 1=1");
    let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if let Some(a) = &action {
        where_sql.push_str(" AND action=?");
        args.push(Box::new(a.clone()));
    }
    if let Some(d) = device_id {
        where_sql.push_str(" AND device_id=?");
        args.push(Box::new(d));
    }
    let arg_refs: Vec<&dyn rusqlite::ToSql> = args
        .iter()
        .map(|a| a.as_ref() as &dyn rusqlite::ToSql)
        .collect();
    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM audit_log{where_sql}"),
            rusqlite::params_from_iter(arg_refs.iter().copied()),
            |r| r.get(0),
        )
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let offset = (page - 1).saturating_mul(page_size);
    // user 空串（存量直写行）以 ui_user 回填展示，见模块头策略。
    let mut stmt = conn
        .prepare(&format!(
            "SELECT id,ts,action,device_id,COALESCE(ip,''),COALESCE(detail,''),\
             CASE WHEN COALESCE(user,'')='' THEN ? ELSE user END \
             FROM audit_log{where_sql} ORDER BY id DESC LIMIT ? OFFSET ?"
        ))
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let ui_user = state.config.ui_user.clone();
    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(
                std::iter::once(&ui_user as &dyn rusqlite::ToSql)
                    .chain(arg_refs.iter().copied())
                    .chain([
                        &page_size as &dyn rusqlite::ToSql,
                        &offset as &dyn rusqlite::ToSql,
                    ]),
            ),
            |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "ts": r.get::<_, i64>(1)?,
                    "action": r.get::<_, String>(2)?,
                    "device_id": r.get::<_, Option<i64>>(3)?,
                    "ip": r.get::<_, String>(4)?,
                    "detail": r.get::<_, String>(5)?,
                    "user": r.get::<_, String>(6)?,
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
    Ok((
        StatusCode::OK,
        Json(json!({
            "items": items,
            "total": total,
            "page": page,
            "page_size": page_size,
            "pages": pages,
        })),
    )
        .into_response())
}

/// GET /metrics：见模块头。指标口径：
/// - bm_devices_total / bm_devices_online：online 按有效设备端点和 lastSeen
///   配置窗口派生（与设备列表一致；原版按 status 列计数，该列
///   永不写 offline 已失真，属刻意偏离）。
/// - bm_audit_events_total：audit_log 行数（只增不删时为 counter）。
/// - bm_login_failures_total{reason}：进程内计数，重启归零。
/// - http_requests_total：进程内计数（排除 /metrics、/api/health），
///   无 label（原版有 handler/method/status label，面板需核对）。
/// 不输出任何设备 IP/凭据/明细 label。DB 查询为三条 COUNT 短查询，
/// 单锁完成；DB 异常返回 503 使抓取失败可见（原版吞异常回旧值）。
async fn metrics(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let expected = state.config.metrics_token.trim();
    if expected.is_empty() {
        return ApiError::not_found("接口不存在").into_response();
    }
    let supplied = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().strip_prefix("Bearer "))
        .map(|t| t.trim().to_string());
    let Some(supplied) = supplied else {
        return ApiError::unauthorized("metrics token required").into_response();
    };
    if !auth::ct_eq(&supplied, expected) {
        return ApiError::unauthorized("metrics token invalid").into_response();
    }

    let counts = (|| -> Result<(i64, i64, i64), String> {
        let conn = lock_db(&state);
        ensure_audit_schema(&conn)?;
        let cutoff = now_ts()
            - if state.config.heartbeat_window_secs > 0 {
                state.config.heartbeat_window_secs
            } else {
                ONLINE_WINDOW_SECS
            };
        let (total, online): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN substr(ip,1,8)<>'__stale_' AND COALESCE(last_seen_source,'')<>'identity_conflict' AND lastSeen>0 AND lastSeen>=?1 \
                 THEN 1 ELSE 0 END),0) FROM devices",
                params![cutoff],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| e.to_string())?;
        let audit_total: i64 = conn
            .query_row("SELECT COUNT(*) FROM audit_log", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        Ok((total, online, audit_total))
    })();
    let (devices_total, devices_online, audit_total) = match counts {
        Ok(c) => c,
        Err(e) => {
            eprintln!("metrics db query failed: {e}");
            return ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "metrics unavailable")
                .into_response();
        }
    };

    let body = format!(
        "# HELP bm_up Service is up (1 = up).\n\
         # TYPE bm_up gauge\n\
         bm_up 1\n\
         # HELP bm_uptime_seconds Process uptime in seconds.\n\
         # TYPE bm_uptime_seconds gauge\n\
         bm_uptime_seconds {}\n\
         # HELP bm_devices_total Total devices currently registered.\n\
         # TYPE bm_devices_total gauge\n\
         bm_devices_total {devices_total}\n\
         # HELP bm_devices_online Devices seen within the online window.\n\
         # TYPE bm_devices_online gauge\n\
         bm_devices_online {devices_online}\n\
         # HELP bm_devices_offline Devices not seen within the online window.\n\
         # TYPE bm_devices_offline gauge\n\
         bm_devices_offline {}\n\
         # HELP bm_audit_events_total Audit events recorded.\n\
         # TYPE bm_audit_events_total counter\n\
         bm_audit_events_total {audit_total}\n\
         # HELP bm_login_failures_total Failed login attempts grouped by reason.\n\
         # TYPE bm_login_failures_total counter\n\
         bm_login_failures_total{{reason=\"bad_credentials\"}} {}\n\
         bm_login_failures_total{{reason=\"rate_limited_ip\"}} {}\n\
         bm_login_failures_total{{reason=\"rate_limited_user\"}} {}\n\
         # HELP http_requests_total HTTP requests served (excluding /metrics and /api/health).\n\
         # TYPE http_requests_total counter\n\
         http_requests_total {}\n",
        uptime_seconds(),
        devices_total - devices_online,
        LOGIN_FAIL_BAD_CREDENTIALS.load(Ordering::Relaxed),
        LOGIN_FAIL_RATE_LIMITED_IP.load(Ordering::Relaxed),
        LOGIN_FAIL_RATE_LIMITED_USER.load(Ordering::Relaxed),
        HTTP_REQUESTS_TOTAL.load(Ordering::Relaxed),
    );
    let mut resp = (StatusCode::OK, body).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
    );
    resp
}
