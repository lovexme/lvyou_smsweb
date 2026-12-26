//! v1.2 B 路：短信收件箱 + 发送结果跟踪（502/503 关联）。
//!
//! 依据：协调者冻结契约（sms_inbox / sms_sent / push_events 字段，501 由
//! A 路入 inbox）+ AI 文档推送短信 501/502/503 分册摘要：
//! - 501 新短信：phNum=发送方、smsBd=正文、smsTs/msgTs、smsMD5 去重（A 路）。
//! - 502 外发成功：已提交运营商、不代表送达；含 phNum/smsBd/slot/tid
//!   （sendsms 带 tid 且启用时原样回送）/smsSendMr 送达 ID 数组。
//! - 503 送达报告：smsSt=0 已送达，96..=127 临时失败仍投递中（后续
//!   503 以最新为准），其余非 0 最终未送达；smsSendMr 单 ID 与 502 配对。
//! 全部设备侧形态未真机验证；字段缺失/别名时按未关联处理，不猜。
//!
//! ## 集成点
//! - lib.rs 已 merge 本模块 router（全局 auth/CSRF 中间件覆盖内，
//!   登录态由中间件保证，handler 不重复鉴权）；前端路由由 D 路接
//!   InboxView。A 路 push.rs 落 push_events 后对 501/502/503 调用
//!   apply_sms_push；501 已由 A 入 inbox，本函数对 501 直接 Ok。
//! - 表由 A 路 db.rs 建（冻结字段）；本模块 ensure_tables 用同字段
//!   CREATE TABLE IF NOT EXISTS 兜底（已建则 no-op）。另建 B 路自有
//!   辅助表 sms_push_links（事件↔发送记录关联/未关联登记，见下）。
//! - 保留期读 config.push_retention_days（BMPUSHRETENTIONDAYS，
//!   默认 90，0=不自动清理）。启动与查询清理口径一致：只删超期
//!   已读，未读短信永不自动删。
//!
//! ## 状态机（sms_sent.status）
//! dispatched（下发前已登记；查询时租约内为 pending，过期为 unknown）→ accepted（设备受理 success=true）→
//! sent（502 已提交运营商）→ delivered（503 smsSt=0）/ failed。
//! unknown = 下发结果无法确认（超时/应答异常），后续 502/503 可推进。
//! 终态 delivered/failed 不被旧事件回退：delivered 不回 sent/failed；
//! failed 不被 502 覆盖（仅更新 detail/last_event_id 留痕）；但 503
//! smsSt=0 是运营商送达事实，可把 failed 纠正为 delivered。
//! 503 临时失败（96..=127）只推进到 sent 并留 detail，不判 failed。
//!
//! ## 关联规则（502/503 → sms_sent，v5.2.1 P1-12）
//! 1. request_key 精确匹配：raw 的 request_key/client_request_id/tid
//!    任一等于 sms_sent.request_key（兼容 cid: 前缀）。注：当前 comm
//!    走原版 /mgr sendsms 未带 tid，tid 匹配待真机确认 sendsms tid
//!    参数后才实际生效；在此之前靠第 2/3 条。
//! 2. smsSendMr 精确匹配（503）：502 关联成功时把其 smsSendMr
//!    列表逐个落 B 路自有表 sms_sent_mr（sent_id/device/slot/
//!    号码归一/mr）；402 sendsms（subType=16, code=0）val 中的
//!    送达 ID 同样捕获（502 未启用时唯一 mr 来源）。503 按
//!    device+mr（+slot/号码已知时须一致）查表，mr 0~255 循环
//!    复用时仅接受事件窗口内唯一候选。升级前 502 只把 mr 写在
//!    sms_sent.detail，查表无果时回退解析 detail 兜底。
//! 3. 模糊匹配（仅单候选）：同 device_id + 同 slot（事件缺 slot
//!    时不限）+ 号码归一化相等 + 创建时间在事件前后 24h 窗内。
//!    未终态候选恰 1 条才关联；多候选（如同号码连发两条）标
//!    「不确定」登记未关联、绝不乱记到最近一条；无未终态时
//!    终态一致候选恰 1 条也可关联留痕（如 delivered 后再来
//!    一条 503 确认），多条同样标不确定。
//! 4. 关联不上/不确定不丢：登记 sms_push_links 未关联行（detail
//!    写明原因/候选数），GET /api/sms/sent 返回 unmatched_count
//!    + unmatched_events（最近 20 条），UI 提示。同 event_id
//!    重复推送幂等：已关联直接 Ok；未关联则重试匹配（发送
//!    记录/mr 可能后补），匹配成功清除未关联登记。
//! 长短信按 MR 分段记录回执，所有分段送达时才置 delivered。
//!
//! ## 保留期 / 隐私
//! - 惰性清理：GET /api/inbox 时删除超过保留期（默认 90 天）且已读的
//!   收件箱行；未读永不自动删。sms_sent 发送记录不自动删（审计价值），
//!   已关联的 sms_push_links 随保留期清理，未关联登记保留待人工处理。
//! - 禁批量导出：无导出 API，UI 无导出入口。短信内容仅存 sms_inbox /
//!   sms_sent 供登录用户 UI 查看；审计日志不记内容（comm_routes 既有
//!   约束），本模块 detail 只记状态码/送达 ID，不记正文。

use rusqlite::OptionalExtension;
use crate::db::now_ts;
use crate::error::{ApiError, ApiResult};
use crate::AppState;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

pub const STATUS_DISPATCHED: &str = "dispatched";
pub const STATUS_ACCEPTED: &str = "accepted";
pub const STATUS_SENT: &str = "sent";
pub const STATUS_DELIVERED: &str = "delivered";
pub const STATUS_FAILED: &str = "failed";
pub const STATUS_UNKNOWN: &str = "unknown";
const ALL_STATUSES: [&str; 7] = [
    "pending",
    STATUS_DISPATCHED,
    STATUS_ACCEPTED,
    STATUS_SENT,
    STATUS_DELIVERED,
    STATUS_FAILED,
    STATUS_UNKNOWN,
];
/// 502/503 模糊关联时间窗（秒）：发送记录创建时间距事件 24h 内。
const MATCH_WINDOW_SECS: i64 = 24 * 3600;
/// 设备时钟与服务器偏差容忍（秒）：窗口上界放宽。
const CLOCK_SKEW_SECS: i64 = 300;
pub const DEFAULT_RETENTION_DAYS: i64 = 90;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/inbox", get(list_inbox))
        .route("/api/inbox/{id}/read", post(mark_read))
        .route("/api/inbox/read-all", post(mark_all_read))
        .route("/api/inbox/read-matching", post(mark_matching_read))
        .route("/api/sms/sent", get(list_sent))
}

// ---------- 建表兜底（冻结字段；A 路已建则 no-op） ----------

pub fn ensure_tables(state: &AppState) -> Result<(), String> {
    let conn = state.db.lock_conn();
    ensure_tables_conn(&conn)
}

fn ensure_tables_conn(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS sms_inbox (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             event_id INTEGER,
             device_id INTEGER,
             dev_id_text TEXT NOT NULL DEFAULT '',
             instance_id TEXT DEFAULT '',
             slot INTEGER,
             peer TEXT NOT NULL DEFAULT '',
             content TEXT NOT NULL DEFAULT '',
             received_ts INTEGER NOT NULL DEFAULT 0,
             event_ts INTEGER NOT NULL DEFAULT 0,
             is_read INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS idx_sms_inbox_received
             ON sms_inbox(received_ts DESC, id DESC);
         CREATE INDEX IF NOT EXISTS idx_sms_inbox_unread
             ON sms_inbox(is_read, device_id);
         CREATE TABLE IF NOT EXISTS sms_sent (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             request_key TEXT NOT NULL UNIQUE,
             dev_id_text TEXT DEFAULT '',
             instance_id TEXT DEFAULT '',
             device_id INTEGER NOT NULL,
             slot INTEGER NOT NULL DEFAULT 1,
             phone TEXT NOT NULL DEFAULT '',
             content TEXT NOT NULL DEFAULT '',
             status TEXT NOT NULL DEFAULT 'dispatched',
             detail TEXT NOT NULL DEFAULT '',
             created_ts INTEGER NOT NULL DEFAULT 0,
             updated_ts INTEGER NOT NULL DEFAULT 0,
             last_event_id INTEGER
         );
         CREATE INDEX IF NOT EXISTS idx_sms_sent_match
             ON sms_sent(device_id, slot, created_ts DESC);
         CREATE INDEX IF NOT EXISTS idx_sms_sent_created
             ON sms_sent(created_ts DESC, id DESC);
         CREATE TABLE IF NOT EXISTS sms_push_links (
             event_id INTEGER PRIMARY KEY,
             sent_id INTEGER,
             msg_type INTEGER NOT NULL DEFAULT 0,
             device_id INTEGER,
             slot INTEGER,
             peer TEXT NOT NULL DEFAULT '',
             event_ts INTEGER NOT NULL DEFAULT 0,
             detail TEXT NOT NULL DEFAULT '',
             updated_ts INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS idx_sms_push_links_unmatched
             ON sms_push_links(sent_id, event_ts DESC);
         CREATE INDEX IF NOT EXISTS idx_sms_pending_mr
             ON sms_push_links(device_id,updated_ts) WHERE sent_id IS NULL AND msg_type=503;
         CREATE TABLE IF NOT EXISTS sms_sent_mr (
             sent_id INTEGER NOT NULL,
             device_id INTEGER NOT NULL,
             slot INTEGER,
             peer_norm TEXT NOT NULL DEFAULT '',
             mr INTEGER NOT NULL,
             created_ts INTEGER NOT NULL DEFAULT 0,
             updated_ts INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY (sent_id, mr)
         );
         CREATE INDEX IF NOT EXISTS idx_sms_sent_mr_lookup
             ON sms_sent_mr(device_id, mr, created_ts DESC);
         CREATE TABLE IF NOT EXISTS sms_part_receipts (
             sent_id INTEGER NOT NULL,
             mr INTEGER NOT NULL,
             sms_st INTEGER NOT NULL,
             event_ts INTEGER NOT NULL,
             PRIMARY KEY(sent_id,mr)
         );",
    )
    .map_err(|e| e.to_string())
}

// ---------- 发送记录落库（comm_routes 亦有同构本地实现，见其注释） ----------

/// 写/更新一条发送记录（request_key 唯一，幂等重放不重复建行）。
/// 已有行时只推进状态且不回退终态：delivered/failed 保持，
/// sent 不被 accepted/dispatched 覆盖。内容存库供 UI，审计不记内容。
#[allow(clippy::too_many_arguments)]
pub fn record_sent(
    state: &AppState,
    request_key: &str,
    device_id: i64,
    slot: i64,
    phone: &str,
    content: &str,
    status: &str,
    detail: &str,
) -> Result<(), String> {
    ensure_tables(state)?;
    let now = now_ts();
    let conn = state.db.lock_conn();
    let written = conn.execute(
        "INSERT INTO sms_sent(request_key,device_id,slot,phone,content,status,detail,created_ts,updated_ts,instance_id,dev_id_text)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8,
            COALESCE((SELECT instance_id FROM devices WHERE id=?2),''),
            COALESCE((SELECT devId FROM devices WHERE id=?2),''))
         ON CONFLICT(request_key) DO UPDATE SET
             status=CASE
                 WHEN sms_sent.status IN ('delivered','failed') THEN sms_sent.status
                 WHEN sms_sent.status='sent' AND excluded.status IN ('dispatched','accepted','unknown')
                     THEN sms_sent.status
                 ELSE excluded.status END,
             detail=excluded.detail,
             updated_ts=excluded.updated_ts
         WHERE sms_sent.device_id=excluded.device_id AND sms_sent.instance_id=excluded.instance_id
           AND sms_sent.instance_id!=''",
        rusqlite::params![request_key, device_id, slot, phone, content, status, detail, now],
    )
    .map_err(|e| e.to_string())?;
    if written != 1 {
        return Err("发送记录设备身份不一致".into());
    }
    Ok(())
}

// ---------- 502/503 关联 ----------

/// 归一化后的推送输入（apply_sms_push 从 PushEvent 适配；测试与协调者
/// 亦可直接构造）。raw 为推送原始字段对象。
#[derive(Clone, Debug)]
pub struct SmsPushInput {
    pub event_id: i64,
    pub msg_type: i64,
    pub device_id: Option<i64>,
    pub dev_id_text: String,
    pub instance_id: String,
    pub slot: Option<i64>,
    pub peer: String,
    pub event_ts: i64,
    pub raw: Value,
}

/// 冻结签名：A 路落 push_events 后调用。归一化字段优先用 PushEvent
/// 已解析值，缺失时回退 raw 原始字段（tid/smsSt/smsSendMr 只在 raw）。
pub fn apply_sms_push(state: &AppState, ev: &crate::push::PushEvent) -> Result<(), String> {
    apply_sms_push_input(state, &sms_push_input(ev))
}

pub(crate) fn apply_sms_push_conn(conn: &rusqlite::Connection, ev: &crate::push::PushEvent) -> Result<(), String> {
    ensure_tables_conn(conn)?;
    apply_sms_push_input_conn(conn, &sms_push_input(ev))
}

fn sms_push_input(ev: &crate::push::PushEvent) -> SmsPushInput {
    let raw = ev.raw.clone();
    SmsPushInput {
        event_id: ev.id,
        msg_type: if ev.msg_type != 0 {
            ev.msg_type
        } else {
            raw_i64(&raw, &["type", "msg_type", "msgType", "typeId"]).unwrap_or(0)
        },
        device_id: ev.device_id,
        instance_id: ev.instance_id.clone(),
        dev_id_text: if ev.dev_id_text.is_empty() {
            raw_str(&raw, &["devId", "dev_id", "dev_id_text"]).unwrap_or_default()
        } else {
            ev.dev_id_text.clone()
        },
        slot: ev.slot.or_else(|| raw_i64(&raw, &["slot"])),
        peer: if ev.peer.is_empty() {
            raw_str(&raw, &["phNum", "phone", "peer"]).unwrap_or_default()
        } else {
            ev.peer.clone()
        },
        event_ts: if ev.event_ts > 0 {
            ev.event_ts
        } else {
            raw_i64(&raw, &["msgTs", "event_ts", "smsTs"]).unwrap_or(0)
        },
        raw,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Outcome {
    /// 502：已提交运营商
    Submitted,
    /// 503 smsSt=0
    Delivered,
    /// 503 临时失败 96..=127，仍投递中
    DeliveryPending,
    /// 最终失败（503 非 0 非临时 / success=false / code!=0）
    Failed,
    /// 503 缺 smsSt 等形态不明：只留痕不改状态
    Unclear,
}

fn classify(input: &SmsPushInput) -> Outcome {
    let raw = &input.raw;
    if let Some(st) = raw_i64(raw, &["smsSt", "sms_st"]) {
        return match st {
            0 => Outcome::Delivered,
            96..=127 => Outcome::DeliveryPending,
            _ => Outcome::Failed,
        };
    }
    if raw.get("success") == Some(&Value::Bool(false)) {
        return Outcome::Failed;
    }
    if let Some(code) = raw_i64(raw, &["code"]) {
        if code != 0 {
            return Outcome::Failed;
        }
    }
    match input.msg_type {
        502 => Outcome::Submitted,
        503 => Outcome::Unclear,
        _ => Outcome::Unclear,
    }
}

/// 状态机转移：终态不回退（delivered 恒保持；failed 仅被 503 送达
/// 事实纠正，不被 502/失败事件覆盖）。
fn next_status(current: &str, outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Delivered => STATUS_DELIVERED,
        Outcome::Failed => {
            if current == STATUS_DELIVERED {
                STATUS_DELIVERED
            } else {
                STATUS_FAILED
            }
        }
        Outcome::Submitted | Outcome::DeliveryPending => match current {
            STATUS_DELIVERED => STATUS_DELIVERED,
            STATUS_FAILED => STATUS_FAILED,
            _ => STATUS_SENT,
        },
        Outcome::Unclear => match current {
            STATUS_DISPATCHED => STATUS_DISPATCHED,
            STATUS_ACCEPTED => STATUS_ACCEPTED,
            STATUS_SENT => STATUS_SENT,
            STATUS_DELIVERED => STATUS_DELIVERED,
            STATUS_FAILED => STATUS_FAILED,
            _ => STATUS_UNKNOWN,
        },
    }
}

fn outcome_detail(input: &SmsPushInput, outcome: Outcome, kept_terminal: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    match (input.msg_type, outcome) {
        (502, Outcome::Submitted) => parts.push("502 已提交运营商".into()),
        (_, Outcome::Delivered) => parts.push("503 已送达".into()),
        (_, Outcome::DeliveryPending) => parts.push("503 投递中（临时失败，等待后续报告）".into()),
        (_, Outcome::Failed) => parts.push(format!("{} 报告失败", input.msg_type)),
        _ => parts.push(format!("{} 报告形态不明，未改状态", input.msg_type)),
    }
    if let Some(st) = raw_i64(&input.raw, &["smsSt", "sms_st"]) {
        parts.push(format!("smsSt={st}"));
    }
    if let Some(mr) = sms_send_mr_text(&input.raw) {
        parts.push(format!("smsSendMr={mr}"));
    }
    if kept_terminal {
        parts.push("终态保持，未被本事件覆盖".into());
    }
    parts.join("；")
}

fn sms_send_mr_text(raw: &Value) -> Option<String> {
    match raw.get("smsSendMr") {
        Some(Value::Array(a)) => {
            let items: Vec<String> = a
                .iter()
                .filter_map(|v| match v {
                    Value::Number(n) => Some(n.to_string()),
                    Value::String(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
            if items.is_empty() {
                None
            } else {
                Some(items.join(","))
            }
        }
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    }
}

fn raw_i64(raw: &Value, keys: &[&str]) -> Option<i64> {
    for k in keys {
        match raw.get(k) {
            Some(Value::Number(n)) => {
                if let Some(v) = n.as_i64() {
                    return Some(v);
                }
            }
            Some(Value::String(s)) => {
                if let Ok(v) = s.trim().parse::<i64>() {
                    return Some(v);
                }
            }
            _ => {}
        }
    }
    None
}

fn raw_str(raw: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        match raw.get(k) {
            Some(Value::String(s)) if !s.trim().is_empty() => return Some(s.trim().to_string()),
            Some(Value::Number(n)) => return Some(n.to_string()),
            _ => {}
        }
    }
    None
}

/// 号码归一化：只留数字，去 0086/86 国家码前缀（11 位手机号形态）。
fn normalize_phone(raw: &str) -> String {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if let Some(rest) = digits.strip_prefix("0086") {
        if rest.len() == 11 {
            return rest.to_string();
        }
    }
    if let Some(rest) = digits.strip_prefix("86") {
        if rest.len() == 11 {
            return rest.to_string();
        }
    }
    digits
}

struct SentRow {
    id: i64,
    device_id: i64,
    status: String,
}

/// 解析 smsSendMr 列表：JSON 数组 [171,172] / 单数值 171 /
/// FORM 逗号串 "171,172" 均可；只收 0..=255 整数（文档取值域）。
fn sms_send_mr_list(raw: &Value) -> Vec<i64> {
    let mut out: Vec<i64> = Vec::new();
    let mut push = |v: i64| {
        if (0..=255).contains(&v) && !out.contains(&v) {
            out.push(v);
        }
    };
    match raw.get("smsSendMr") {
        Some(Value::Array(items)) => {
            for item in items {
                match item {
                    Value::Number(n) => {
                        if let Some(v) = n.as_i64() {
                            push(v);
                        }
                    }
                    Value::String(s) => {
                        for part in s.split(',') {
                            if let Ok(v) = part.trim().parse::<i64>() {
                                push(v);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Some(Value::Number(n)) => {
            if let Some(v) = n.as_i64() {
                push(v);
            }
        }
        Some(Value::String(s)) => {
            for part in s.split(',') {
                if let Ok(v) = part.trim().parse::<i64>() {
                    push(v);
                }
            }
        }
        _ => {}
    }
    out
}

/// 402 sendsms 的 val 送达 ID：code=0 时 val 为单个 ID 或逗号
/// 分隔多 ID；失败时 val 是原因文本，解析为空自然不落。
fn ack_val_mr_list(raw: &Value) -> Vec<i64> {
    let mut out = Vec::new();
    if let Some(s) = raw_str(raw, &["val"]) {
        for part in s.split(',') {
            if let Ok(v) = part.trim().parse::<i64>() {
                if (0..=255).contains(&v) && !out.contains(&v) {
                    out.push(v);
                }
            }
        }
    }
    out
}

/// 把 mr 列表落 sms_sent_mr（502 关联成功 / 402 捕获时调用）。
/// created_ts 取发送记录创建时间（mr 复用时按此排序取最近）。
fn record_sent_mr(
    conn: &rusqlite::Connection,
    sent_id: i64,
    device_id: i64,
    slot: Option<i64>,
    peer: &str,
    mrs: &[i64],
    now: i64,
) -> Result<(), String> {
    if mrs.is_empty() {
        return Ok(());
    }
    let created_ts: i64 = conn
        .query_row(
            "SELECT COALESCE(created_ts,0) FROM sms_sent WHERE id=?1",
            rusqlite::params![sent_id],
            |r| r.get(0),
        )
        .unwrap_or(now);
    for mr in mrs {
        conn.execute(
            "INSERT INTO sms_sent_mr(sent_id,device_id,slot,peer_norm,mr,created_ts,updated_ts)
             VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(sent_id,mr) DO UPDATE SET
                 device_id=excluded.device_id, slot=excluded.slot,
                 peer_norm=excluded.peer_norm, updated_ts=excluded.updated_ts",
            rusqlite::params![
                sent_id,
                device_id,
                slot,
                normalize_phone(peer),
                mr,
                created_ts,
                now
            ],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 使用消息产生时间限定候选。网络积压不能把匹配窗口延长到接收时刻。
fn epoch_seconds(ts: i64) -> i64 {
    if ts > 10_000_000_000 { ts / 1000 } else { ts }
}

fn event_anchor(input: &SmsPushInput, now: i64) -> i64 {
    // 503 的 msgTs 是设备上报时间。离线积压后的上报可能跨过 MR 的复用周期。
    let ts = if input.msg_type == 503 {
        raw_i64(&input.raw, &["smsScts"])
            .filter(|x| *x > 0)
            .or_else(|| raw_i64(&input.raw, &["smsDt"]).filter(|x| *x > 0))
            .unwrap_or(input.event_ts)
    } else {
        input.event_ts
    };
    let ts = epoch_seconds(ts);
    if ts > 0 {
        ts.min(now)
    } else {
        now
    }
}

/// MR 会循环复用。同一时间窗内有多个候选时，宁可保留未关联记录。
fn lookup_sent_by_mr(
    conn: &rusqlite::Connection,
    device_id: i64,
    input: &SmsPushInput,
    mr: i64,
    now: i64,
) -> Result<(Option<SentRow>, usize), String> {
    let anchor = event_anchor(input, now);
    let peer = normalize_phone(&input.peer);
    let mut stmt = conn
        .prepare(
            "SELECT s.id,s.status,s.phone,s.slot,s.detail,m.mr
         FROM sms_sent s LEFT JOIN sms_sent_mr m ON s.id=m.sent_id AND m.mr=?2
         WHERE s.device_id=?1 AND s.instance_id=?5 AND ?5!='' AND s.created_ts BETWEEN ?3 AND ?4
         AND (m.mr IS NOT NULL OR (s.detail LIKE '%smsSendMr=%'
              AND NOT EXISTS (SELECT 1 FROM sms_sent_mr x WHERE x.sent_id=s.id)))",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(
            rusqlite::params![
                device_id,
                mr,
                anchor - MATCH_WINDOW_SECS,
                anchor + CLOCK_SKEW_SECS,
                input.instance_id
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                ))
            },
        )
        .map_err(|e| e.to_string())?;
    let mut candidate = None;
    for r in rows {
        let (id, status, phone, slot, detail, known) = r.map_err(|e| e.to_string())?;
        if input.slot.is_some_and(|s| s != slot)
            || (!peer.is_empty() && normalize_phone(&phone) != peer)
        {
            continue;
        }
        let mut legacy = vec![];
        if known.is_none() {
            let ids = detail
                .split_once("smsSendMr=")
                .map(|(_, tail)| {
                    tail.split(|c: char| !(c.is_ascii_digit() || c == ','))
                        .next()
                        .unwrap_or("")
                })
                .unwrap_or("");
            legacy = sms_send_mr_list(&json!({"smsSendMr":ids}));
            if !legacy.contains(&mr) {
                continue;
            }
        }
        if candidate.is_some() {
            return Ok((None, 2));
        }
        candidate = Some((
            SentRow {
                id,
                device_id,
                status,
            },
            legacy,
            slot,
            phone,
        ));
    }
    if let Some((row, legacy, slot, phone)) = candidate {
        record_sent_mr(conn, row.id, device_id, Some(slot), &phone, &legacy, now)?;
        Ok((Some(row), 1))
    } else {
        Ok((None, 0))
    }
}

fn sent_parts(conn: &rusqlite::Connection, id: i64) -> Result<Vec<Value>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT m.mr,r.sms_st FROM sms_sent_mr m
         LEFT JOIN sms_part_receipts r ON m.sent_id=r.sent_id AND m.mr=r.mr
         WHERE m.sent_id=?1 ORDER BY m.rowid",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([id], |r| {
            let st = r.get::<_, Option<i64>>(1)?;
            let status = match st {
                Some(0) => "delivered",
                Some(96..=127) | None => "pending",
                _ => "failed",
            };
            Ok(json!({"mr":r.get::<_,i64>(0)?, "status":status,"smsSt":st}))
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}
fn resolve_device_id_conn(conn: &rusqlite::Connection, input: &SmsPushInput) -> Result<Option<i64>, String> {
    if input.device_id.is_some() || input.dev_id_text.is_empty() {
        return Ok(input.device_id);
    }
    conn.query_row(
        "SELECT id FROM devices WHERE devId=?1 LIMIT 1",
        rusqlite::params![input.dev_id_text],
        |r| r.get::<_, i64>(0),
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// request_key/tid 精确匹配。返回 (命中行, 键命中但设备不符)。
fn match_by_request_key(
    conn: &rusqlite::Connection,
    input: &SmsPushInput,
    device_id: Option<i64>,
) -> Result<(Option<SentRow>, bool), String> {
    let mut key_device_mismatch = false;
    for key in ["request_key", "client_request_id", "tid"] {
        let Some(k) = raw_str(&input.raw, &[key]) else {
            continue;
        };
        for candidate in [k.clone(), format!("cid:{k}")] {
            let row = conn
                .query_row(
                    "SELECT id,device_id,status,COALESCE(instance_id,''),slot,phone FROM sms_sent WHERE request_key=?1",
                    rusqlite::params![candidate],
                    |r| {
                        Ok((SentRow {
                            id: r.get(0)?,
                            device_id: r.get(1)?,
                            status: r.get(2)?,
                        }, r.get::<_, String>(3)?, r.get::<_, i64>(4)?, r.get::<_, String>(5)?))
                    },
                )
                .optional().map_err(|e| e.to_string())?;
            if let Some((row, sent_instance, sent_slot, sent_phone)) = row {
                // A reused numeric ID or an unbound legacy row cannot identify hardware.
                if device_id != Some(row.device_id) || sent_instance.is_empty()
                    || sent_instance != input.instance_id
                    || input.slot.is_some_and(|slot|slot != sent_slot)
                    || (!input.peer.trim().is_empty() && normalize_phone(&input.peer) != normalize_phone(&sent_phone))
                {
                    key_device_mismatch = true;
                    continue;
                }
                return Ok((Some(row), key_device_mismatch));
            }
        }
    }
    Ok((None, key_device_mismatch))
}

/// 模糊候选收集：同设备+卡槽+号码归一+24h 窗。返回
/// (未终态候选, 终态一致候选)，均按创建时间倒序。
/// 调用方只在恰 1 条时关联，多条标不确定（P1-12）。
fn fuzzy_candidates(
    conn: &rusqlite::Connection,
    input: &SmsPushInput,
    device_id: i64,
    outcome: Outcome,
    now: i64,
) -> Result<(Vec<SentRow>, Vec<SentRow>), String> {
    let anchor = event_anchor(input, now);
    let mut stmt = conn
        .prepare(
            "SELECT id,device_id,slot,phone,status FROM sms_sent \
             WHERE device_id=?1 AND instance_id=?4 AND ?4!='' AND created_ts>=?2 AND created_ts<=?3 \
             ORDER BY created_ts DESC, id DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(
            rusqlite::params![
                device_id,
                anchor - MATCH_WINDOW_SECS,
                anchor + CLOCK_SKEW_SECS,
                input.instance_id
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .map_err(|e| e.to_string())?;
    let want_peer = normalize_phone(&input.peer);
    let mut non_terminal: Vec<SentRow> = Vec::new();
    let mut terminal_consistent: Vec<SentRow> = Vec::new();
    for row in rows {
        let (id, dev, slot, phone, status) = row.map_err(|e| e.to_string())?;
        if let Some(s) = input.slot {
            if s != slot {
                continue;
            }
        }
        if normalize_phone(&phone) != want_peer {
            continue;
        }
        let terminal = status == STATUS_DELIVERED || status == STATUS_FAILED;
        if !terminal {
            non_terminal.push(SentRow {
                id,
                device_id: dev,
                status,
            });
            if non_terminal.len() >= 2 {
                break;
            }
        } else {
            // 终态一致（如 delivered 后再来 503 确认）可关联留痕，
            // 但优先级低于任何未终态记录。
            let consistent = (status == STATUS_DELIVERED && outcome == Outcome::Delivered)
                || (status == STATUS_FAILED && outcome == Outcome::Failed);
            if consistent && terminal_consistent.len() < 2 {
                terminal_consistent.push(SentRow {
                    id,
                    device_id: dev,
                    status,
                });
            }
        }
    }
    Ok((non_terminal, terminal_consistent))
}

/// 402 sendsms（subType=16, code=0）val 送达 ID 捕获：
/// tid 精确或模糊单候选才落 sms_sent_mr；多候选/无候选
/// 不猜、不登记（502 仍可补落 mr）。不推进发送状态。
fn capture_ack_mr(conn: &rusqlite::Connection, input: &SmsPushInput) -> Result<(), String> {
    let sub_type = raw_i64(&input.raw, &["subType", "sub_type"]);
    let code = raw_i64(&input.raw, &["code"]).unwrap_or(0);
    if sub_type != Some(16) || code != 0 {
        return Ok(());
    }
    let mrs = ack_val_mr_list(&input.raw);
    if mrs.is_empty() {
        return Ok(());
    }
    let now = now_ts();
    let device_id = resolve_device_id_conn(conn, input)?;
    let (matched, mismatch) = match_by_request_key(conn, input, device_id)?;
    let matched = match matched {
        Some(row) => Some(row),
        None if !mismatch => match device_id {
            Some(d) if !input.peer.trim().is_empty() => {
                let (non_terminal, _) = fuzzy_candidates(conn, input, d, Outcome::Submitted, now)?;
                if non_terminal.len() == 1 {
                    non_terminal.into_iter().next()
                } else {
                    None
                }
            }
            _ => None,
        },
        None => None,
    };
    if let Some(row) = matched {
        record_sent_mr(
            conn,
            row.id,
            row.device_id,
            input.slot,
            &input.peer,
            &mrs,
            now,
        )?;
        replay_receipts(conn, row.device_id, &mrs, now)?;
    }
    Ok(())
}

// 402 / 502 晚于 503 时，按本次新增分段重查已落库的无主回执。
// 在同一事务内复用正常关联规则，不能仅凭 MR 强行绑定本条短信。
fn replay_receipts(
    conn: &rusqlite::Connection,
    device: i64,
    mrs: &[i64],
    now: i64,
) -> Result<(), String> {
    if mrs.is_empty() {
        return Ok(());
    }
    let mut q = conn
        .prepare_cached(
            "SELECT l.event_id,l.slot,l.peer,l.event_ts,p.raw_json,COALESCE(p.instance_id,'')
      FROM sms_push_links l JOIN push_events p ON p.id=l.event_id
      WHERE l.sent_id IS NULL AND l.device_id=?1 AND l.msg_type=503 AND p.msg_type=503
      AND l.updated_ts>=?2 ORDER BY l.event_id",
        )
        .map_err(|e| e.to_string())?;
    let rows = q
        .query_map(rusqlite::params![device, now - MATCH_WINDOW_SECS], |r| {
            let raw: String = r.get(4)?;
            Ok(SmsPushInput {
                event_id: r.get(0)?,
                slot: r.get(1)?,
                peer: r.get(2)?,
                event_ts: r.get(3)?,
                raw: serde_json::from_str(&raw).unwrap_or(Value::Null),
                device_id: Some(device),
                instance_id: r.get(5)?,
                dev_id_text: String::new(),
                msg_type: 503,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut pending = Vec::new();
    for row in rows {
        let ev = row.map_err(|e| e.to_string())?;
        if let [mr] = sms_send_mr_list(&ev.raw).as_slice() {
            if mrs.contains(mr) {
                pending.push(ev)
            }
        }
    }
    for ev in pending {
        apply_receipt_tx(conn, &ev, now)?;
    }
    Ok(())
}

pub fn apply_sms_push_input(state: &AppState, input: &SmsPushInput) -> Result<(), String> {
    ensure_tables(state)?;
    let conn = state.db.lock_conn();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    apply_sms_push_input_conn(&tx, input)?;
    tx.commit().map_err(|e| e.to_string())
}

fn apply_sms_push_input_conn(conn: &rusqlite::Connection, input: &SmsPushInput) -> Result<(), String> {
    match input.msg_type {
        402 => capture_ack_mr(conn, input),
        502 | 503 => apply_receipt_tx(conn, input, now_ts()),
        _ => Ok(()),
    }
}
fn apply_receipt_tx(
    conn: &rusqlite::Connection,
    input: &SmsPushInput,
    now: i64,
) -> Result<(), String> {
    let outcome = classify(input);
    // 幂等：同 event 已关联过则直接返回，不重复推进状态。
    if input.event_id > 0 {
        let linked: Option<Option<i64>> = conn
            .query_row(
                "SELECT sent_id FROM sms_push_links WHERE event_id=?1",
                rusqlite::params![input.event_id],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional().map_err(|e| e.to_string())?;
        if let Some(Some(_)) = linked {
            return Ok(());
        }
    }

    // 解析 device_id：入参优先，其次按 devId 文本查登记设备。
    let device_id = resolve_device_id_conn(conn, input)?;

    // 1) request_key/tid 精确匹配。
    let (mut matched, key_device_mismatch) = match_by_request_key(conn, input, device_id)?;
    let mut uncertain_candidates: usize = 0;

    let mrs = sms_send_mr_list(&input.raw);
    let supplied_mr = input.msg_type == 503 && input.raw.get("smsSendMr").is_some();
    // 显式 MR 没有匹配时不能靠号码强行归入另一条发送记录。
    if matched.is_none() && !key_device_mismatch && supplied_mr {
        if let (Some(d), [mr]) = (device_id, mrs.as_slice()) {
            (matched, uncertain_candidates) = lookup_sent_by_mr(conn, d, input, *mr, now)?;
        }
    }
    if matched.is_none() && !key_device_mismatch && !supplied_mr {
        if let (Some(d), false) = (device_id, input.peer.trim().is_empty()) {
            let (non_terminal, terminal_consistent) =
                fuzzy_candidates(conn, input, d, outcome, now)?;
            if non_terminal.len() == 1 {
                matched = non_terminal.into_iter().next();
            } else if non_terminal.len() > 1 {
                uncertain_candidates = non_terminal.len();
            } else if terminal_consistent.len() == 1 {
                matched = terminal_consistent.into_iter().next();
            } else if terminal_consistent.len() > 1 {
                uncertain_candidates = terminal_consistent.len();
            }
        }
    }

    if let Some(row) = matched.as_ref().filter(|_| input.msg_type == 503) {
        let parts = sent_parts(conn, row.id)?;
        if (supplied_mr || !parts.is_empty())
            && (mrs.len() != 1 || !parts.iter().any(|p| p["mr"] == mrs[0]))
        {
            matched = None;
        }
    }
    match matched {
        Some(row) => {
            let mut new_status = next_status(&row.status, outcome);
            let kept_terminal = (row.status == STATUS_DELIVERED || row.status == STATUS_FAILED)
                && new_status == row.status;
            let mut detail = outcome_detail(input, outcome, kept_terminal);
            if input.msg_type == 503 {
                if let ([mr], Some(st)) =
                    (mrs.as_slice(), raw_i64(&input.raw, &["smsSt", "sms_st"]))
                {
                    let ts = raw_i64(&input.raw, &["smsDt"])
                        .filter(|ts| *ts > 0)
                        .unwrap_or(if input.event_ts > 0 {
                            input.event_ts
                        } else {
                            now
                        });
                    let ts = epoch_seconds(ts);
                    conn.execute(
                        "INSERT INTO sms_part_receipts(sent_id,mr,sms_st,event_ts) VALUES(?1,?2,?3,?4)
                         ON CONFLICT(sent_id,mr) DO UPDATE SET sms_st=excluded.sms_st,event_ts=excluded.event_ts
                         WHERE sms_part_receipts.sms_st!=0 AND excluded.event_ts>=sms_part_receipts.event_ts",
                        rusqlite::params![row.id,mr,st,ts]
                    ).map_err(|e|e.to_string())?;
                    let parts = sent_parts(conn, row.id)?;
                    let done = parts.iter().filter(|p| p["status"] == "delivered").count();
                    let failed = parts.iter().filter(|p| p["status"] == "failed").count();
                    new_status = if row.status == STATUS_DELIVERED {
                        STATUS_DELIVERED
                    } else if failed > 0 {
                        STATUS_FAILED
                    } else if done == parts.len() {
                        STATUS_DELIVERED
                    } else {
                        STATUS_SENT
                    };
                    detail = format!(
                        "503 回执，已送达 {done}/{} 段，失败 {failed} 段",
                        parts.len()
                    );
                }
            }
            conn.execute(
                "UPDATE sms_sent SET status=?2, detail=?3, updated_ts=?4, \
                 last_event_id=CASE WHEN ?5>0 THEN ?5 ELSE last_event_id END \
                 WHERE id=?1",
                rusqlite::params![row.id, new_status, detail, now, input.event_id],
            )
            .map_err(|e| e.to_string())?;
            // 502 落 smsSendMr，供后续 503 精确关联（P1-12）。
            if input.msg_type == 502 {
                record_sent_mr(
                    conn,
                    row.id,
                    row.device_id,
                    input.slot,
                    &input.peer,
                    &mrs,
                    now,
                )?;
                replay_receipts(conn, row.device_id, &mrs, now)?;
            }
            upsert_link(conn, input, device_id, Some(row.id), &detail, now)?;
            Ok(())
        }
        None => {
            // 关联不上/不确定不丢：登记未关联，API/UI 可见；返回
            // Ok 让 A 路正常回 2xx，避免设备无意义重试（重试亦
            // 可再匹配，如 mr/发送记录后补）。
            let reason = if key_device_mismatch {
                "request_key 命中但设备不符，未关联".to_string()
            } else if uncertain_candidates > 1 {
                format!(
                    "同设备/卡槽/号码有 {uncertain_candidates} 条候选发送记录且无 tid/smsSendMr 精确键，关联不确定，未记到任一条"
                )
            } else if supplied_mr {
                "分段标识无匹配或不完整，暂未关联".to_string()
            } else if device_id.is_none() {
                "设备未登记，未关联到发送记录".to_string()
            } else if input.peer.trim().is_empty() {
                "事件缺号码，未关联到发送记录".to_string()
            } else {
                "24h 内无同设备/卡槽/号码的发送记录，未关联".to_string()
            };
            let detail = format!("{}；{reason}", outcome_detail(input, outcome, false));
            upsert_link(conn, input, device_id, None, &detail, now)?;
            Ok(())
        }
    }
}

fn upsert_link(
    conn: &rusqlite::Connection,
    input: &SmsPushInput,
    device_id: Option<i64>,
    sent_id: Option<i64>,
    detail: &str,
    now: i64,
) -> Result<(), String> {
    // event_id<=0（A 路未给 push_events id 的兜底）：以 NULL 插入自增行，
    // 未关联仍可见，但无法幂等去重（集成时 A 应传真实 id）。
    let event_id: Option<i64> = if input.event_id > 0 {
        Some(input.event_id)
    } else {
        None
    };
    conn.execute(
        "INSERT INTO sms_push_links(event_id,sent_id,msg_type,device_id,slot,peer,event_ts,detail,updated_ts)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
         ON CONFLICT(event_id) DO UPDATE SET
             sent_id=excluded.sent_id, msg_type=excluded.msg_type,
             device_id=excluded.device_id, slot=excluded.slot,
             peer=excluded.peer, event_ts=excluded.event_ts,
             detail=excluded.detail, updated_ts=excluded.updated_ts",
        rusqlite::params![
            event_id,
            sent_id,
            input.msg_type,
            device_id,
            input.slot,
            input.peer,
            input.event_ts,
            detail,
            now
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

// ---------- 保留期 ----------

/// BMPUSHRETENTIONDAYS（A 路 config）：默认 90，0=不自动清理。
pub fn retention_days(state: &AppState) -> i64 {
    state.config.push_retention_days.clamp(0, 3650)
}

/// 惰性清理：只删超过保留期且已读的收件箱行（未读永不自动删）+
/// 已关联的旧 link 登记。返回删除的收件箱行数。
pub fn cleanup_read_inbox(state: &AppState, days: i64) -> Result<usize, String> {
    if days <= 0 {
        return Ok(0);
    }
    ensure_tables(state)?;
    let now = now_ts();
    let cutoff = now - days.saturating_mul(86_400);
    let mut db = state.db.lock_conn();
    let conn = db.transaction().map_err(|e| e.to_string())?;
    let deleted = crate::db::Db::expire_read(&conn, cutoff, now).map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM sms_push_links WHERE sent_id IS NOT NULL AND updated_ts<?1",
        [cutoff],
    )
    .map_err(|e| e.to_string())?;
    conn.commit().map_err(|e| e.to_string())?;
    Ok(deleted)
}

// ---------- API（登录态由全局中间件保证） ----------

fn json_ok(body: Value) -> Response {
    (StatusCode::OK, Json(body)).into_response()
}

fn parse_page(q: &HashMap<String, String>) -> (i64, i64) {
    let page = q
        .get("page")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(1)
        .max(1);
    let page_size = q
        .get("page_size")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(20)
        .clamp(1, 100);
    (page, page_size)
}

fn parse_device_filter(q: &HashMap<String, String>) -> ApiResult<Option<i64>> {
    match q.get("device_id") {
        None => Ok(None),
        Some(v) if v.trim().is_empty() => Ok(None),
        Some(v) => v
            .trim()
            .parse::<i64>()
            .map(Some)
            .map_err(|_| ApiError::bad_request("device_id 不合法")),
    }
}

fn like_escape(q: &str) -> String {
    let mut out = String::with_capacity(q.len() + 2);
    out.push('%');
    for c in q.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

fn internal() -> ApiError {
    ApiError::internal("服务器内部错误")
}

fn inbox_match(index: usize) -> String {
    format!("(peer LIKE ?{index} ESCAPE '\\' OR content LIKE ?{index} ESCAPE '\\' \
              OR dev_id_text LIKE ?{index} ESCAPE '\\')")
}

fn read_cutoff(days: i64) -> i64 {
    if days == 0 { 0 } else { now_ts() - days * 86_400 }
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ReadScope {
    q: String,
    through_id: i64,
    unread: i64,
    expired: i64,
}

// Cap the mutation at the highest matching unread id seen when displaying
// the count. New arrivals while the confirmation dialog is open stay unread.
fn read_scope(
    conn: &rusqlite::Connection, q: &str, through: i64, days: i64,
) -> rusqlite::Result<ReadScope> {
    let filter = if q.is_empty() { "1".to_string() } else { inbox_match(3) };
    let sql = format!(
        "SELECT COALESCE(MAX(id),0), COUNT(*),
                COUNT(CASE WHEN received_ts>0 AND received_ts<?1 THEN 1 END)
         FROM sms_inbox WHERE is_read=0 AND id<=?2 AND {filter}"
    );
    let cutoff = read_cutoff(days);
    let pattern = like_escape(q);
    let mut args: Vec<&dyn rusqlite::ToSql> = vec![&cutoff, &through];
    if !q.is_empty() { args.push(&pattern); }
    conn.query_row(&sql, rusqlite::params_from_iter(args), |row| {
        Ok(ReadScope {
            q: q.to_owned(), through_id: row.get(0)?, unread: row.get(1)?, expired: row.get(2)?,
        })
    })
}

async fn mark_matching_read(State(state): State<Arc<AppState>>, body: Bytes) -> ApiResult<Response> {
    let scope: ReadScope = serde_json::from_slice(&body)
        .map_err(|_| ApiError::bad_request("请刷新收件箱后重新确认标记范围"))?;
    if scope.through_id <= 0 || scope.unread <= 0 || scope.q != scope.q.trim() {
        return Err(ApiError::bad_request("标记范围无效，请刷新收件箱"));
    }
    ensure_tables(&state).map_err(|_| internal())?;
    let mut db = state.db.lock_conn();
    let tx = db.transaction().map_err(|_| internal())?;
    let current = read_scope(&tx, &scope.q, scope.through_id, retention_days(&state))
        .map_err(|_| internal())?;
    if current.through_id != scope.through_id || current.unread != scope.unread
        || current.expired != scope.expired
    {
        return Err(ApiError::new(StatusCode::CONFLICT, "未读短信或保留期限已变化，请刷新后重新确认"));
    }
    let sql = "UPDATE sms_inbox SET is_read=1 WHERE is_read=0 AND id<=?1";
    let updated = if scope.q.is_empty() {
        tx.execute(sql, [scope.through_id])
    } else {
        tx.execute(&format!("{sql} AND {}", inbox_match(2)),
            rusqlite::params![scope.through_id, like_escape(&scope.q)])
    }.map_err(|_| internal())?;
    if updated as i64 != current.unread { return Err(internal()); }
    let unread: i64 = tx.query_row("SELECT COUNT(*) FROM sms_inbox WHERE is_read=0", [], |r| r.get(0))
        .map_err(|_| internal())?;
    tx.commit().map_err(|_| internal())?;
    Ok(json_ok(json!({"ok":true, "updated":updated, "unread_count":unread})))
}

/// GET /api/inbox?page&page_size&q&device_id&unread
/// -> {items,total,page,page_size,pages,unread_count}
/// item: id/device_id/devId/slot/peer/content/received_ts/event_ts/is_read
async fn list_inbox(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    ensure_tables(&state).map_err(|_| internal())?;
    // 惰性清理已读旧件（失败不阻断查询，见模块头保留期策略）。
    if let Err(e) = cleanup_read_inbox(&state, retention_days(&state)) {
        eprintln!("inbox 保留期清理失败（已跳过）: {e}");
    }
    let (page, page_size) = parse_page(&q);
    let device_id = parse_device_filter(&q)?;
    let unread_only = matches!(
        q.get("unread").map(|v| v.trim()),
        Some("1") | Some("true") | Some("yes")
    );
    let keyword = q.get("q").map(|v| v.trim().to_string()).unwrap_or_default();

    let mut conds: Vec<String> = Vec::new();
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if let Some(d) = device_id {
        conds.push("device_id=?1 AND instance_id=(SELECT NULLIF(instance_id,'') FROM devices WHERE id=?1)".into());
        params.push(Box::new(d));
    }
    if unread_only {
        conds.push("is_read=0".to_string());
    }
    if !keyword.is_empty() {
        let i = params.len() + 1;
        conds.push(inbox_match(i));
        params.push(Box::new(like_escape(&keyword)));
    }
    let where_sql = if conds.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conds.join(" AND "))
    };
    let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|b| b.as_ref()).collect();

    let conn = state.db.lock_conn();
    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM sms_inbox {where_sql}"),
            param_refs.as_slice(),
            |r| r.get(0),
        )
        .map_err(|_| internal())?;
    // Header polling only needs the badge count, not another full search.
    let scope = if device_id.is_none() && q.get("read_scope").is_some_and(|v| v == "1") {
        Some(read_scope(&conn, &keyword, i64::MAX, retention_days(&state)).map_err(|_| internal())?)
    } else { None };
    // unread_count 按 device_id 口径（徽标语义），不受 q/unread 过滤影响。
    let unread_count: i64 = match device_id {
        Some(d) => conn.query_row(
            "SELECT COUNT(*) FROM sms_inbox WHERE is_read=0 AND device_id=?1
             AND instance_id=(SELECT NULLIF(instance_id,'') FROM devices WHERE id=?1)",
            rusqlite::params![d],
            |r| r.get(0),
        ),
        None => conn.query_row("SELECT COUNT(*) FROM sms_inbox WHERE is_read=0", [], |r| {
            r.get(0)
        }),
    }
    .map_err(|_| internal())?;

    let offset = (page - 1).saturating_mul(page_size);
    let mut stmt = conn
        .prepare(&format!(
            "SELECT id,device_id,COALESCE(dev_id_text,''),slot,COALESCE(peer,''),COALESCE(content,''),
                    COALESCE(received_ts,0),COALESCE(event_ts,0),COALESCE(is_read,0),COALESCE(instance_id,''),
                    EXISTS (SELECT 1 FROM devices d WHERE d.id=sms_inbox.device_id AND d.instance_id=sms_inbox.instance_id) \
             FROM sms_inbox {where_sql} \
             ORDER BY received_ts DESC, id DESC LIMIT ?{} OFFSET ?{}",
            params.len() + 1,
            params.len() + 2
        ))
        .map_err(|_| internal())?;
    let mut all_params = param_refs.clone();
    all_params.push(&page_size);
    all_params.push(&offset);
    let rows = stmt
        .query_map(all_params.as_slice(), |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "device_id": r.get::<_, Option<i64>>(1)?,
                "devId": r.get::<_, String>(2)?,
                "slot": r.get::<_, Option<i64>>(3)?,
                "peer": r.get::<_, String>(4)?,
                "content": r.get::<_, String>(5)?,
                "received_ts": r.get::<_, i64>(6)?,
                "event_ts": r.get::<_, i64>(7)?,
                "is_read": r.get::<_, i64>(8)? != 0,
                "instance_id": r.get::<_, String>(9)?,
                "current_instance": r.get::<_, bool>(10)?,
            }))
        })
        .map_err(|_| internal())?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|_| internal())?);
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
        "unread_count": unread_count,
        "retention_days": retention_days(&state),
        "read_scope": scope,
    })))
}

fn unread_count_now(state: &AppState, device_id: Option<i64>) -> ApiResult<i64> {
    let conn = state.db.lock_conn();
    match device_id {
        Some(d) => conn.query_row(
            "SELECT COUNT(*) FROM sms_inbox WHERE is_read=0 AND device_id=?1
             AND instance_id=(SELECT NULLIF(instance_id,'') FROM devices WHERE id=?1)",
            rusqlite::params![d],
            |r| r.get(0),
        ),
        None => conn.query_row("SELECT COUNT(*) FROM sms_inbox WHERE is_read=0", [], |r| {
            r.get(0)
        }),
    }
    .map_err(|_| internal())
}

/// POST /api/inbox/{id}/read -> {ok, unread_count}
async fn mark_read(State(state): State<Arc<AppState>>, Path(id): Path<i64>) -> ApiResult<Response> {
    ensure_tables(&state).map_err(|_| internal())?;
    let updated = {
        let conn = state.db.lock_conn();
        conn.execute(
            "UPDATE sms_inbox SET is_read=1 WHERE id=?1",
            rusqlite::params![id],
        )
        .map_err(|_| internal())?
    };
    if updated == 0 {
        return Err(ApiError::not_found("短信不存在"));
    }
    Ok(json_ok(json!({
        "ok": true,
        "unread_count": unread_count_now(&state, None)?,
    })))
}

/// POST /api/inbox/read-all {device_id?} -> {ok, updated, unread_count}
async fn mark_all_read(State(state): State<Arc<AppState>>, body: Bytes) -> ApiResult<Response> {
    ensure_tables(&state).map_err(|_| internal())?;
    let device_id: Option<i64> = if body.is_empty() {
        None
    } else {
        let v: Value =
            serde_json::from_slice(&body).map_err(|_| ApiError::bad_request("请求体格式错误"))?;
        if !v.is_object() {
            return Err(ApiError::bad_request("请求体必须为对象"));
        }
        if v.get("q").is_some() || v.get("through_id").is_some() {
            return Err(ApiError::bad_request("按条件标记已读请使用 read-matching 接口"));
        }
        match v.get("device_id").or_else(|| v.get("deviceId")) {
            None | Some(Value::Null) => None,
            Some(Value::Number(n)) => Some(
                n.as_i64().filter(|id| *id > 0)
                    .ok_or_else(|| ApiError::bad_request("device_id 不合法"))?,
            ),
            Some(_) => return Err(ApiError::bad_request("device_id 不合法")),
        }
    };
    let updated = {
        let conn = state.db.lock_conn();
        match device_id {
            Some(d) => conn.execute(
                "UPDATE sms_inbox SET is_read=1 WHERE is_read=0 AND device_id=?1
             AND instance_id=(SELECT NULLIF(instance_id,'') FROM devices WHERE id=?1)",
                rusqlite::params![d],
            ),
            None => conn.execute("UPDATE sms_inbox SET is_read=1 WHERE is_read=0", []),
        }
        .map_err(|_| internal())?
    };
    Ok(json_ok(json!({
        "ok": true,
        "updated": updated,
        "unread_count": unread_count_now(&state, device_id)?,
    })))
}

// 仅读取时按 replay_only 的租约解释下发占位。列表、筛选、搜索、分页共用
// 同一个截止时间，不改变台账，迟到的设备应答和推送仍能正常推进状态。
const SENT_VIEW: &str =
    "(SELECT id,request_key,device_id,dev_id_text,instance_id,slot,phone,content,status AS stored_status,
    CASE WHEN status IS NULL OR status='' THEN 'unknown' WHEN status!='dispatched' THEN status
         WHEN created_ts>=?1 THEN 'pending' ELSE 'unknown' END AS status,
    CASE WHEN status!='dispatched' OR status IS NULL THEN COALESCE(detail,'')
         WHEN created_ts>=?1 THEN '等待设备受理确认'
         ELSE '未在时限内获得确认，请先核对发送结果，避免重复发送' END AS detail,
    created_ts,updated_ts,last_event_id FROM sms_sent) s";

/// GET /api/sms/sent?page&page_size&q&device_id&status
/// -> {items,total,page,page_size,pages,unmatched_count,unmatched_events}
async fn list_sent(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    ensure_tables(&state).map_err(|_| internal())?;
    let (page, page_size) = parse_page(&q);
    let device_id = parse_device_filter(&q)?;
    let status = q
        .get("status")
        .map(|v| v.trim().to_string())
        .unwrap_or_default();
    if !status.is_empty() && !ALL_STATUSES.contains(&status.as_str()) {
        return Err(ApiError::bad_request("status 不合法"));
    }
    let keyword = q.get("q").map(|v| v.trim().to_string()).unwrap_or_default();

    let mut conds: Vec<String> = Vec::new();
    let cutoff = now_ts().saturating_sub(crate::comm_routes::sms_pending_lease_secs(&state));
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(cutoff)];
    if let Some(d) = device_id {
        conds.push("s.device_id=?2 AND s.instance_id=(SELECT NULLIF(instance_id,'') FROM devices WHERE id=?2)".into());
        params.push(Box::new(d));
    }
    // 用原始状态列缩小索引范围。旧版“已下发”筛选作为 pending 的别名。
    match status.as_str() {
        "" => {}
        STATUS_DISPATCHED | "pending" => {
            conds.push("s.stored_status='dispatched' AND s.status='pending'".into())
        }
        STATUS_UNKNOWN => {
            conds.push("(s.stored_status IS NULL OR s.stored_status IN ('','dispatched','unknown')) AND s.status='unknown'".into())
        }
        _ => {
            conds.push(format!("s.stored_status=?{}", params.len() + 1));
            params.push(Box::new(status));
        }
    }
    if !keyword.is_empty() {
        let i = params.len() + 1;
        conds.push(format!(
            "(s.phone LIKE ?{i} ESCAPE '\\' OR s.content LIKE ?{i} ESCAPE '\\' \
             OR s.request_key LIKE ?{i} ESCAPE '\\' OR s.detail LIKE ?{i} ESCAPE '\\')"
        ));
        params.push(Box::new(like_escape(&keyword)));
    }
    let where_sql = if conds.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conds.join(" AND "))
    };
    let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|b| b.as_ref()).collect();

    let conn = state.db.lock_conn();
    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM {SENT_VIEW} {where_sql}"),
            param_refs.as_slice(),
            |r| r.get(0),
        )
        .map_err(|_| internal())?;
    let offset = (page - 1).saturating_mul(page_size);
    let mut stmt = conn
        .prepare(&format!(
            "SELECT s.id,COALESCE(s.request_key,''),s.device_id,COALESCE(s.dev_id_text,''),s.slot,COALESCE(s.phone,''),\
             COALESCE(s.content,''),s.status,s.detail,COALESCE(s.created_ts,0),COALESCE(s.updated_ts,0),s.last_event_id,COALESCE(s.instance_id,''),
                 EXISTS (SELECT 1 FROM devices d WHERE d.id=s.device_id AND d.instance_id=s.instance_id) \
             FROM {SENT_VIEW} {where_sql} \
             ORDER BY s.created_ts DESC, s.id DESC LIMIT ?{} OFFSET ?{}",
            params.len() + 1,
            params.len() + 2
        ))
        .map_err(|_| internal())?;
    let mut all_params = param_refs.clone();
    all_params.push(&page_size);
    all_params.push(&offset);
    let rows = stmt
        .query_map(all_params.as_slice(), |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "request_key": r.get::<_, String>(1)?,
                "device_id": r.get::<_, Option<i64>>(2)?,
                "devId": r.get::<_, String>(3)?,
                "slot": r.get::<_, Option<i64>>(4)?,
                "phone": r.get::<_, String>(5)?,
                "content": r.get::<_, String>(6)?,
                "status": r.get::<_, String>(7)?,
                "detail": r.get::<_, String>(8)?,
                "created_ts": r.get::<_, i64>(9)?,
                "updated_ts": r.get::<_, i64>(10)?,
                "last_event_id": r.get::<_, Option<i64>>(11)?,
                "instance_id": r.get::<_, String>(12)?,
                "current_instance": r.get::<_, bool>(13)?,
            }))
        })
        .map_err(|_| internal())?;
    let mut items = Vec::new();
    for row in rows {
        let mut item = row.map_err(|_| internal())?;
        let id = item["id"].as_i64().ok_or_else(internal)?;
        item["parts"] = Value::Array(sent_parts(&conn, id).map_err(|_| internal())?);
        items.push(item);
    }

    // 未关联事件（按 device_id 口径）：计数 + 最近 20 条明细供 UI 提示。
    let (unmatched_count, unmatched_events) = {
        let count: i64 = match device_id {
            Some(d) => conn.query_row(
                "SELECT COUNT(*) FROM sms_push_links WHERE sent_id IS NULL AND device_id=?1
                  AND event_id IN (SELECT id FROM push_events WHERE device_id=?1
                    AND instance_id=(SELECT NULLIF(instance_id,'') FROM devices WHERE id=?1))",
                rusqlite::params![d],
                |r| r.get(0),
            ),
            None => conn.query_row(
                "SELECT COUNT(*) FROM sms_push_links WHERE sent_id IS NULL",
                [],
                |r| r.get(0),
            ),
        }
        .map_err(|_| internal())?;
        let mut stmt = conn
            .prepare(
                "SELECT event_id,msg_type,device_id,slot,peer,event_ts,detail \
                 FROM sms_push_links WHERE sent_id IS NULL \
                 AND (?1 IS NULL OR (device_id=?1 AND event_id IN (
                    SELECT id FROM push_events WHERE device_id=?1
                      AND instance_id=(SELECT NULLIF(instance_id,'') FROM devices WHERE id=?1)))) \
                 ORDER BY event_ts DESC, event_id DESC LIMIT 20",
            )
            .map_err(|_| internal())?;
        let rows = stmt
            .query_map(rusqlite::params![device_id], |r| {
                Ok(json!({
                    "event_id": r.get::<_, i64>(0)?,
                    "msg_type": r.get::<_, i64>(1)?,
                    "device_id": r.get::<_, Option<i64>>(2)?,
                    "slot": r.get::<_, Option<i64>>(3)?,
                    "peer": r.get::<_, String>(4)?,
                    "event_ts": r.get::<_, i64>(5)?,
                    "detail": r.get::<_, String>(6)?,
                }))
            })
            .map_err(|_| internal())?;
        let mut events = Vec::new();
        for row in rows {
            events.push(row.map_err(|_| internal())?);
        }
        (count, events)
    };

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
        "unmatched_count": unmatched_count,
        "unmatched_events": unmatched_events,
    })))
}
