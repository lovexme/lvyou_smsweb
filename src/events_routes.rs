//! v1.2 C路：通话/事件中心后端。
//!
//! 分工（冻结契约）：A路建 `push_events`/`call_records` 表并落
//! push_events、解析推送为 `crate::push::PushEvent`；本模块负责
//! 1. `apply_call_push`：601-603 来电 / 620-623 去电聚合为
//!    call_records（状态 ringing/answered/ended、dialing/ringing/
//!    answered/ended，时长派生）；641/642 按键只记事件、明文脱敏；
//!    401/402 命令应答与拨号/挂机/接听受理关联（有可关联通话则更新
//!    状态，无则只留事件中心、不丢）；683-696 音频、202-209/301
//!    设备状态只落事件中心（A路已落），本模块不改通话记录。
//! 2. `GET /api/events`、`GET /api/calls` 查询 API（登录由 lib.rs
//!    全局中间件把关；raw 仅 `?raw=1` 且会话用户名非空时返回脱敏值）。
//!
//! PushEvent 字段假设（A路并行实现，集成时如字段名不同只改
//! `EvView::from_event` 一处适配）：
//! `id:i64, msg_type:i64, sub_type:Option<i64>, code:Option<i64>,
//!  device_id:Option<i64>, dev_id:String, slot:Option<i64>,
//!  peer:String, summary:String, raw:serde_json::Value,
//!  event_ts:i64, received_ts:i64`（summary/parse_status 本模块不依赖）。
//! 通话时间戳/号码从 raw 读（telStartTs/telConnectedTs/telEndTs/
//! phNum，数值或字符串均可），与 AI 文档推送通话分册字段一致：
//! 601/602/620/621 可能无 phNum，603/622 才有对方号码，故聚合
//! 先按 device+slot+direction+时间窗找已有记录、后补 peer，
//! call_key 一经生成不随 peer 补齐而变更。
//!
//! push_events 列名运行时自适应（PRAGMA table_info + 候选名映射），
//! A路表结构细节差异不影响查询；表不存在时本模块按假设 schema
//! 幂等建表兜底（CREATE IF NOT EXISTS，不覆盖 A路已建表）。
//! call_records 列按冻结契约：id/call_key(unique)/device_id/
//! dev_id_text/direction/slot/peer/state/started_ts/answered_ts/
//! ended_ts/duration_secs/last_event_id/updated_ts。

use crate::db::now_ts;
use crate::devices::redact_value;
use crate::error::{ApiError, ApiResult};
use crate::platform::RequestAuditContext;
use crate::AppState;
use axum::extract::{Extension, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/events", get(list_events))
        .route("/api/calls", get(list_calls))
}

// ---------- PushEvent 适配层（集成差异只改此处） ----------

struct EvView {
    id: i64,
    msg_type: i64,
    sub_type: Option<i64>,
    code: Option<i64>,
    device_id: Option<i64>,
    instance_id: String,
    dev_id: String,
    source_ip: String,
    slot: Option<i64>,
    peer: String,
    raw: Value,
    event_ts: i64,
    received_ts: i64,
}

impl EvView {
    fn from_event(ev: &crate::push::PushEvent) -> Self {
        EvView {
            id: ev.id,
            msg_type: ev.msg_type,
            sub_type: ev.sub_type,
            code: ev.code,
            device_id: ev.device_id,
            instance_id: ev.instance_id.clone(),
            dev_id: ev.dev_id.trim().to_string(),
            source_ip: ev.source_ip.clone(),
            slot: ev.slot,
            peer: ev.peer.trim().to_string(),
            raw: ev.raw.clone(),
            event_ts: ev.event_ts,
            received_ts: ev.received_ts,
        }
    }
    /// 事件发生时间：event_ts 优先，缺失用接收时间，再缺失用当前时间。
    fn ts(&self) -> i64 {
        if self.event_ts > 0 {
            self.event_ts
        } else if self.received_ts > 0 {
            self.received_ts
        } else {
            now_ts()
        }
    }
    fn raw_i64(&self, keys: &[&str]) -> i64 {
        for k in keys {
            match self.raw.get(k) {
                Some(Value::Number(n)) => {
                    if let Some(v) = n.as_i64() {
                        if v > 0 {
                            return v;
                        }
                    }
                }
                Some(Value::String(s)) => {
                    if let Ok(v) = s.trim().parse::<i64>() {
                        if v > 0 {
                            return v;
                        }
                    }
                }
                _ => {}
            }
        }
        0
    }
    /// 解析可为负值或 0 的状态码/错误码（与 raw_i64 分离，后者仅认正值
    /// 供时间戳/卡槽/子类型使用，避免负错误码被归零误判为成功）。
    fn raw_code_i64(&self, keys: &[&str]) -> Option<i64> {
        for k in keys {
            match self.raw.get(k) {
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
    fn raw_str(&self, keys: &[&str]) -> String {
        for k in keys {
            match self.raw.get(k) {
                Some(Value::String(s)) if !s.trim().is_empty() => return s.trim().to_string(),
                Some(Value::Number(n)) => return n.to_string(),
                _ => {}
            }
        }
        String::new()
    }
    fn peer(&self) -> String {
        if !self.peer.is_empty() {
            return self.peer.clone();
        }
        self.raw_str(&["phNum", "phnum", "phone", "peer", "telNum", "number"])
    }
    fn slot(&self) -> Option<i64> {
        self.slot.filter(|s| *s > 0).or_else(|| {
            let v = self.raw_i64(&["slot", "sid"]);
            if v > 0 {
                Some(v)
            } else {
                None
            }
        })
    }
    fn dev_id(&self) -> String {
        if !self.dev_id.is_empty() {
            return self.dev_id.clone();
        }
        self.raw_str(&["devId", "dev_id", "dev_id_text"])
    }
    // Unknown devices cannot be joined across transport sources. If no
    // source is available at all, preserve events individually.
    fn unbound_key(&self) -> String {
        let source = self.source_ip.parse::<std::net::IpAddr>()
            .map(|ip| ip.to_string())
            .unwrap_or_else(|_| format!("event#{}", self.id));
        let id = self.dev_id();
        format!("unbound:{}:{}:{}|", source, id.len(), id)
    }

}

// ---------- 建表兜底 / 列名自适应 ----------

fn ensure_tables_conn(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS push_events (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             msg_type INTEGER NOT NULL DEFAULT 0,
             sub_type INTEGER,
             code INTEGER,
             device_id INTEGER,
             dev_id_text TEXT NOT NULL DEFAULT '',
             slot INTEGER,
             peer TEXT NOT NULL DEFAULT '',
             summary TEXT NOT NULL DEFAULT '',
             parse_status TEXT NOT NULL DEFAULT 'ok',
             raw_json TEXT NOT NULL DEFAULT '',
             event_ts INTEGER NOT NULL DEFAULT 0,
             received_ts INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS call_records (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             call_key TEXT NOT NULL UNIQUE,
             instance_id TEXT NOT NULL DEFAULT '',
             device_id INTEGER,
             dev_id_text TEXT NOT NULL DEFAULT '',
             direction TEXT NOT NULL DEFAULT '',
             slot INTEGER,
             peer TEXT NOT NULL DEFAULT '',
             state TEXT NOT NULL DEFAULT '',
             started_ts INTEGER NOT NULL DEFAULT 0,
             started_estimated INTEGER NOT NULL DEFAULT 0,
             answered_ts INTEGER NOT NULL DEFAULT 0,
             ended_ts INTEGER NOT NULL DEFAULT 0,
             duration_secs INTEGER NOT NULL DEFAULT 0,
             last_event_id INTEGER NOT NULL DEFAULT 0,
             updated_ts INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS idx_call_records_device
             ON call_records(device_id, started_ts);
         CREATE INDEX IF NOT EXISTS idx_call_records_state
             ON call_records(state, updated_ts);",
    )
    .map_err(|e| e.to_string())
}

/// push_events 逻辑列 -> 实际列名（A路表结构差异自适应）。
fn push_columns(conn: &rusqlite::Connection) -> HashMap<&'static str, String> {
    let mut existing: Vec<String> = Vec::new();
    if let Ok(mut stmt) = conn.prepare("PRAGMA table_info(push_events)") {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) {
            for r in rows.flatten() {
                existing.push(r);
            }
        }
    }
    let candidates: &[(&str, &[&str])] = &[
        ("id", &["id"]),
        ("msg_type", &["msg_type", "type", "msgType"]),
        ("sub_type", &["sub_type", "subType"]),
        ("code", &["code"]),
        ("device_id", &["device_id"]),
        ("dev_id_text", &["dev_id_text", "dev_id", "devId"]),
        ("slot", &["slot"]),
        ("peer", &["peer", "ph_num", "phNum", "phone"]),
        ("summary", &["summary"]),
        ("parse_status", &["parse_status", "status"]),
        ("raw", &["raw_json", "raw", "payload", "body", "raw_text"]),
        ("event_ts", &["event_ts", "msg_ts"]),
        ("received_ts", &["received_ts", "created_ts", "ts"]),
    ];
    let mut out = HashMap::new();
    for (logical, names) in candidates {
        if let Some(found) = names.iter().find(|n| existing.iter().any(|e| e == *n)) {
            out.insert(*logical, found.to_string());
        }
    }
    out
}

fn col_expr(cols: &HashMap<&'static str, String>, logical: &str, cast: &str) -> String {
    match cols.get(logical) {
        Some(actual) => format!("CAST(\"{actual}\" AS {cast})"),
        None if cast == "TEXT" => "''".to_string(),
        None => "NULL".to_string(),
    }
}

// ---------- 通话聚合 ----------

/// telStartTs 是强键。只有缺失起始时间时，才用事件时间估计，
/// 并允许后续明确起始时间校正。升级前的存量记录按强键保护。
const CALL_WINDOW_SECS: i64 = 2 * 3600;
const START_TOLERANCE_SECS: i64 = 300;
/// 401/402 受理关联窗：命令应答应在拨号/挂机后短时间内到达。
const ACK_WINDOW_SECS: i64 = 10 * 60;

fn state_rank(state: &str) -> i64 {
    match state {
        "dialing" => 1,
        "ringing" => 2,
        "answered" => 3,
        "ended" | "failed" => 4,
        _ => 0,
    }
}

struct CallRow {
    id: i64,
    peer: String,
    state: String,
    started_ts: i64,
    estimated: bool,
    answered_ts: i64,
    ended_ts: i64,
}

fn resolve_device_id(_conn: &rusqlite::Connection, ev: &EvView) -> Result<Option<i64>, String> {
    // Ingress already resolved and bound the instance. Do not re-resolve
    // an unknown event against a later registration.
    Ok(ev.device_id.filter(|i| *i > 0))
}

/// 找可聚合的已有通话：同设备（device_id 或 dev_id_text）+同方向，
/// slot 已知时须一致（或记录 slot 未知），peer 已知时须一致或记录
/// peer 未知。不同的明确起点永不合并。无起点的新起呼不吸收前一通，
/// 乱序的无起点中间事件仅在已有通话的时间范围内补录。
fn find_call(
    conn: &rusqlite::Connection,
    device_id: Option<i64>,
    dev_id_text: &str,
    direction: &str,
    peer: &str,
    anchor_ts: i64,
    ev: &EvView,
) -> Result<Option<CallRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id,COALESCE(peer,''),COALESCE(state,''),\
             COALESCE(started_ts,0),COALESCE(answered_ts,0),COALESCE(ended_ts,0),started_estimated \
             FROM call_records \
             WHERE direction=?1 AND COALESCE(instance_id,'')=?11 \
               AND ((?2 IS NOT NULL AND device_id=?2) \
                    OR (?2 IS NULL AND device_id IS NULL AND dev_id_text=?3 AND substr(call_key,1,length(?12))=?12)) \
               AND (?4 IS NULL OR slot IS NULL OR slot=?4) \
               AND (?5='' OR COALESCE(peer,'')='' OR peer=?5) \
               AND (started_ts=?6
                 OR (started_estimated=1 AND started_ts BETWEEN ?6 AND ?6+?8
                     AND (?9 OR ?10))
                 OR (NOT ?9 AND NOT ?10 AND started_ts<=?6
                     AND ((state NOT IN ('ended','failed') AND ABS(updated_ts-?6)<=?7)
                          OR (ended_ts>0 AND ?6<=ended_ts))))
             ORDER BY ABS(COALESCE(started_ts,0)-?6) ASC, id DESC LIMIT 1",
        )
        .map_err(|e| e.to_string())?;
    let row = stmt
        .query_row(
            rusqlite::params![
                direction,
                device_id,
                dev_id_text,
                ev.slot(),
                peer,
                anchor_ts,
                CALL_WINDOW_SECS,
                START_TOLERANCE_SECS,
                ev.raw_i64(&["telStartTs", "tel_start_ts"]) > 0,
                matches!(ev.msg_type, 601 | 620),
                ev.instance_id,
                ev.unbound_key(),
            ],
            |r| {
                Ok(CallRow {
                    id: r.get(0)?,
                    peer: r.get(1)?,
                    state: r.get(2)?,
                    started_ts: r.get(3)?,
                    answered_ts: r.get(4)?,
                    ended_ts: r.get(5)?,
                    estimated: r.get(6)?,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(row)
}

fn epoch_seconds(ts: i64) -> i64 {
    if ts > 10_000_000_000 { ts / 1000 } else { ts }
}

fn duration(answered_ts: i64, ended_ts: i64) -> i64 {
    if answered_ts > 0 && ended_ts >= answered_ts {
        ended_ts - answered_ts
    } else {
        0
    }
}

/// 601-603 / 620-623 聚合写入。状态只进不退（重试乱序不回滚），
/// 优先设备明确起点，最早 answered、最晚 ended，时长 answered->ended 派生。
fn apply_call_event(
    conn: &rusqlite::Connection,
    ev: &EvView,
    direction: &str,
    new_state: &str,
) -> Result<(), String> {
    let device_id = resolve_device_id(conn, ev)?;
    let dev_id_text = ev.dev_id();
    let slot = ev.slot();
    let peer = ev.peer();
    let ts = ev.ts();
    let tel_start = epoch_seconds(ev.raw_i64(&["telStartTs", "tel_start_ts"]));
    let tel_connected = epoch_seconds(ev.raw_i64(&["telConnectedTs", "tel_connected_ts"]));
    let tel_end = epoch_seconds(ev.raw_i64(&["telEndTs", "tel_end_ts"]));
    let started = if tel_start > 0 { tel_start } else { ts };
    let answered = if tel_connected > 0 {
        tel_connected
    } else if new_state == "answered" {
        ts
    } else {
        0
    };
    let ended = if tel_end > 0 {
        tel_end
    } else if new_state == "ended" {
        ts
    } else {
        0
    };

    let existing = find_call(conn, device_id, &dev_id_text, direction, &peer, started, ev)?;
    match existing {
        Some(row) => {
            let state = if state_rank(new_state) >= state_rank(&row.state) {
                new_state
            } else {
                row.state.as_str()
            };
            let started_ts = if row.estimated {
                started.min(row.started_ts)
            } else {
                row.started_ts
            };
            let answered_ts = match (row.answered_ts, answered) {
                (0, s) => s,
                (s, 0) => s,
                (a, b) => a.min(b),
            };
            let ended_ts = row.ended_ts.max(ended);
            let peer_final = if row.peer.is_empty() {
                peer.as_str()
            } else {
                row.peer.as_str()
            };
            conn.execute(
                "UPDATE call_records SET device_id=COALESCE(device_id,?2), \
                 dev_id_text=CASE WHEN dev_id_text='' THEN ?3 ELSE dev_id_text END, \
                 slot=COALESCE(slot,?4), peer=?5, state=?6, started_ts=?7, \
                 answered_ts=?8, ended_ts=?9, duration_secs=?10, \
                 last_event_id=?11, updated_ts=MAX(updated_ts,?12), started_estimated=?13 WHERE id=?1",
                rusqlite::params![
                    row.id,
                    device_id,
                    dev_id_text,
                    slot,
                    peer_final,
                    state,
                    started_ts,
                    answered_ts,
                    ended_ts,
                    duration(answered_ts, ended_ts),
                    ev.id,
                    ts,
                    row.estimated && tel_start == 0,
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        None => {
            // call_key=device+slot+peer+时间窗锚点；无 peer 时
            // device+slot+direction+锚点（peer 后补不改 key）。
            let dev_key = match device_id {
                Some(id) => format!("dev#{id}|instance:{}", ev.instance_id),
                None => ev.unbound_key(),
            };
            // 估计起点可能在后续事件中校正，避免它占用下一通明确起点的键。
            let suffix = if tel_start == 0 { "|estimated" } else { "" };
            let call_key = format!(
                "{dev_key}|slot:{}|{direction}|peer:{peer}|start:{started}{suffix}",
                slot.map(|s| s.to_string()).unwrap_or_default()
            );
            conn.execute(
                "INSERT INTO call_records(call_key,device_id,dev_id_text,direction,\
                 slot,peer,state,started_ts,answered_ts,ended_ts,duration_secs,\
                 last_event_id,updated_ts,started_estimated,instance_id) \
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15) \
                 ON CONFLICT(call_key) DO UPDATE SET \
                 state=CASE WHEN excluded.state='ended' THEN 'ended' ELSE call_records.state END, \
                 peer=CASE WHEN call_records.peer='' THEN excluded.peer ELSE call_records.peer END, \
                 answered_ts=CASE WHEN call_records.answered_ts=0 THEN excluded.answered_ts \
                                  ELSE call_records.answered_ts END, \
                 ended_ts=MAX(call_records.ended_ts,excluded.ended_ts), \
                 duration_secs=CASE WHEN MAX(call_records.ended_ts,excluded.ended_ts)>0 \
                       AND (CASE WHEN call_records.answered_ts=0 THEN excluded.answered_ts \
                                 ELSE call_records.answered_ts END)>0 \
                     THEN MAX(call_records.ended_ts,excluded.ended_ts) \
                          -(CASE WHEN call_records.answered_ts=0 THEN excluded.answered_ts \
                                 ELSE call_records.answered_ts END) ELSE 0 END, \
                 last_event_id=excluded.last_event_id, updated_ts=excluded.updated_ts",
                rusqlite::params![
                    call_key,
                    device_id,
                    dev_id_text,
                    direction,
                    slot,
                    peer,
                    new_state,
                    started,
                    answered,
                    ended,
                    duration(answered, ended),
                    ev.id,
                    ts,
                    tel_start == 0,
                    ev.instance_id,
                ],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// 641/642 按键：不存明文。A路已落的 push_events 行就地脱敏
/// summary 与 raw 中的 note/key/dtmf（事件本身保留）。
fn redact_keypress_event(conn: &rusqlite::Connection, ev: &EvView) -> Result<(), String> {
    let cols = push_columns(conn);
    let label = if ev.msg_type == 641 {
        "通话本地按键（内容已脱敏）"
    } else {
        "通话远程按键（内容已脱敏）"
    };
    if let Some(summary_col) = cols.get("summary") {
        conn.execute(
            &format!("UPDATE push_events SET \"{summary_col}\"=?2 WHERE id=?1"),
            rusqlite::params![ev.id, label],
        ).map_err(|e| e.to_string())?;
    }
    if let Some(raw_col) = cols.get("raw") {
        let redacted = redact_event_raw(ev.msg_type, &ev.raw).to_string();
        conn.execute(
            &format!("UPDATE push_events SET \"{raw_col}\"=?2 WHERE id=?1"),
            rusqlite::params![ev.id, redacted],
        ).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// raw 脱敏（回显与落库同口径，v5.2.1 P1-11）：统一走
/// push::redact_push_value（IMSI/ICCID/IMEI/msIsdn 尾 4、
/// smsVCode/token/password 整体打码、402 val 内嵌 JSON 递归、
/// 641/642 按键打码、正文不误伤），再叠 devices::redact_value
/// 通用键打码。存量行 raw_json 即便含明文（升级前落库），
/// API 回显亦不回明文。
pub fn redact_event_raw(msg_type: i64, raw: &Value) -> Value {
    redact_value(&crate::push::redact_push_value(raw, Some(msg_type)))
}

/// 401/402 命令应答关联。sub_type：21 telanswer / 23 teldial /
/// 24 telhangup（AI 文档命令应答分册）。语义：
/// - 401 code=0 仅「已受理开始执行」，不等于拨通/挂断完成：
///   只更新 last_event_id，不推进通话状态；
/// - 402 code=0 已处理：挂机->ended、接听->answered，
///   拨号本身不推进（结果以 620-623 为准）；
/// - code!=0 明确失败：拨号未接通的去电标 failed；
///   挂机/接听失败不改状态（通话可能仍在继续）；
/// - 关联不上任何通话记录时不建幽灵记录，事件已在事件中心。
fn apply_ack_event(conn: &rusqlite::Connection, ev: &EvView) -> Result<(), String> {
    let Some(sub) = ev.sub_type.or_else(|| {
        let v = ev.raw_i64(&["subType", "sub_type"]);
        if v > 0 {
            Some(v)
        } else {
            None
        }
    }) else {
        return Ok(());
    };
    if !matches!(sub, 21 | 23 | 24) {
        return Ok(());
    }
    let code = ev.code.or_else(|| ev.raw_code_i64(&["code"]));
    let device_id = resolve_device_id(conn, ev)?;
    let dev_id_text = ev.dev_id();
    let ts = ev.ts();
    // 应答只推进唯一匹配的未结束通话。卡槽未知且存在多条时仅保留原事件。
    let direction_filter = match sub {
        23 => " AND direction='outgoing'",
        21 => " AND direction='incoming'",
        _ => "",
    };
    let sql = format!(
        "SELECT id,COALESCE(state,''),COALESCE(answered_ts,0) FROM call_records \
         WHERE state NOT IN ('ended','failed'){direction_filter} \
           AND ((?1 IS NOT NULL AND device_id=?1) OR (?1 IS NULL AND device_id IS NULL AND dev_id_text=?2 AND substr(call_key,1,length(?7))=?7)) \
           AND COALESCE(instance_id,'')=?6 AND (?5 IS NULL OR slot=?5) AND started_ts<=?3 \
           AND ABS(COALESCE(updated_ts,0)-?3)<=?4 \
         LIMIT 2"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query_map(
            rusqlite::params![device_id, dev_id_text, ts, ACK_WINDOW_SECS, ev.slot(), ev.instance_id, ev.unbound_key()],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .map_err(|e| e.to_string())?;
    let Some((id, state, answered_ts)) = rows.next().transpose().map_err(|e| e.to_string())? else {
        return Ok(());
    };
    if rows
        .next()
        .transpose()
        .map_err(|e| e.to_string())?
        .is_some()
    {
        return Ok(());
    }
    let (new_state, new_answered, new_ended) = match (sub, ev.msg_type, code) {
        // 挂机已处理 -> 结束
        (24, 402, Some(0)) => ("ended", answered_ts, ts),
        // 接听已处理 -> 接通
        (21, 402, Some(0)) if state == "ringing" => (
            "answered",
            if answered_ts > 0 { answered_ts } else { ts },
            0,
        ),
        // 拨号明确失败且未接通 -> failed
        (23, _, Some(c)) if c != 0 && state != "answered" => ("failed", answered_ts, ts),
        // 其余（401 受理、拨号 402、挂机/接听失败、缺 code）：只记关联
        _ => (state.as_str(), answered_ts, 0),
    };
    conn.execute(
        "UPDATE call_records SET state=?2, answered_ts=?3, \
         ended_ts=CASE WHEN ?4>0 THEN MAX(ended_ts,?4) ELSE ended_ts END, \
         duration_secs=CASE WHEN ?4>0 AND ?3>0 THEN MAX(ended_ts,?4)-?3 \
                            ELSE duration_secs END, \
         last_event_id=?5, updated_ts=?6 WHERE id=?1",
        rusqlite::params![id, new_state, new_answered, new_ended, ev.id, ts],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// A路落 push_events 后调用：按 msg_type 聚合通话/关联应答/脱敏按键。
/// 683-696、202-209、301 及其余类型只落事件中心，此处无操作。
pub fn apply_call_push(state: &AppState, ev: &crate::push::PushEvent) -> Result<(), String> {
    let conn = state.db.lock_conn();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    apply_call_push_conn(&tx, ev)?;
    tx.commit().map_err(|e| e.to_string())
}

pub(crate) fn apply_call_push_conn(conn: &rusqlite::Connection, ev: &crate::push::PushEvent) -> Result<(), String> {
    let view = EvView::from_event(ev);
    ensure_tables_conn(conn)?;
    match view.msg_type {
        601 => apply_call_event(conn, &view, "incoming", "ringing"),
        602 => apply_call_event(conn, &view, "incoming", "answered"),
        603 => apply_call_event(conn, &view, "incoming", "ended"),
        620 => apply_call_event(conn, &view, "outgoing", "dialing"),
        621 => apply_call_event(conn, &view, "outgoing", "ringing"),
        622 => apply_call_event(conn, &view, "outgoing", "answered"),
        623 => apply_call_event(conn, &view, "outgoing", "ended"),
        641 | 642 => redact_keypress_event(conn, &view),
        401 | 402 => apply_ack_event(conn, &view),
        _ => Ok(()),
    }
}

// ---------- 查询 API ----------

fn json_ok(body: Value) -> Response {
    (StatusCode::OK, Json(body)).into_response()
}

fn q_i64(q: &HashMap<String, String>, key: &str) -> Option<i64> {
    q.get(key).and_then(|v| v.trim().parse::<i64>().ok())
}

fn validate_filters(q: &HashMap<String, String>) -> ApiResult<()> {
    for key in ["device_id", "from", "to", "type", "msg_type"] {
        if let Some(raw) = q.get(key) {
            if raw.is_empty() { continue; }
            let value = raw.trim();
            let n = q_i64(q, key);
            if !value.bytes().all(|b| b.is_ascii_digit()) || n.is_none()
                || (key == "device_id" && n == Some(0))
            {
                return Err(ApiError::bad_request(format!("参数 {key} 不合法")));
            }
        }
    }
    if matches!((q_i64(q, "from"), q_i64(q, "to")), (Some(a), Some(b)) if a > b) {
        return Err(ApiError::bad_request("开始时间不能晚于结束时间"));
    }
    Ok(())
}

fn paging(q: &HashMap<String, String>) -> ApiResult<(i64, i64)> {
    crate::list_query::validate_keyword(q.get("q").map_or("", |v| v.trim()))?;
    crate::list_query::paging(
        q.get("page").map(String::as_str),
        q.get("page_size").map(String::as_str),
        50,
        1000,
    )
}

fn envelope(items: Vec<Value>, total: i64, page: i64, page_size: i64) -> Value {
    json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
        "pages": if total == 0 { 0 } else { (total + page_size - 1) / page_size },
    })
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

/// GET /api/events?page&page_size&device_id&type&from&to&q[&raw=1]
/// item：id/msg_type/sub_type/code/device_id/devId/slot/peer/summary/
/// parse_status/received_ts/event_ts；raw 默认不返回，raw=1 且已登录
/// 才返回脱敏 raw。641/642 summary 恒为脱敏文案（不回按键明文）。
async fn list_events(
    State(state): State<Arc<AppState>>,
    ctx: Option<Extension<RequestAuditContext>>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    validate_filters(&q)?;
    let (page, page_size) = paging(&q)?;
    let want_raw = q
        .get("raw")
        .map(|v| v == "1" || v == "true")
        .unwrap_or(false)
        && ctx
            .as_ref()
            .map(|Extension(c)| !c.username.is_empty())
            .unwrap_or(false);
    let conn = state.db.lock_conn();
    ensure_tables_conn(&conn).map_err(|_| ApiError::internal("服务器内部错误"))?;
    let cols = push_columns(&conn);
    let e = |logical: &str, cast: &str| col_expr(&cols, logical, cast);

    let mut where_sql = String::from(" WHERE 1=1");
    let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if let Some(device_id) = q_i64(&q, "device_id") {
        where_sql.push_str(&format!(" AND {}=?", e("device_id", "INTEGER")));
        where_sql.push_str(" AND instance_id<>'' AND instance_id=(SELECT d.instance_id FROM devices d WHERE d.id=push_events.device_id)");
        args.push(Box::new(device_id));
    }
    if let Some(t) = q_i64(&q, "type").or_else(|| q_i64(&q, "msg_type")) {
        where_sql.push_str(&format!(" AND {}=?", e("msg_type", "INTEGER")));
        args.push(Box::new(t));
    }
    // 时间过滤按事件时间（缺失回退接收时间）
    let ts_expr = format!(
        "CASE WHEN COALESCE({},0)>0 THEN {} ELSE COALESCE({},0) END",
        e("event_ts", "INTEGER"),
        e("event_ts", "INTEGER"),
        e("received_ts", "INTEGER")
    );
    if let Some(from) = q_i64(&q, "from") {
        where_sql.push_str(&format!(" AND {ts_expr}>=?"));
        args.push(Box::new(from));
    }
    if let Some(to) = q_i64(&q, "to") {
        where_sql.push_str(&format!(" AND {ts_expr}<=?"));
        args.push(Box::new(to));
    }
    let keyword = q.get("q").map(|s| s.trim().to_string()).unwrap_or_default();
    if !keyword.is_empty() {
        let pattern = format!("%{}%", escape_like(&keyword));
        where_sql.push_str(&format!(
            " AND (LOWER({}) LIKE LOWER(?) ESCAPE '\\' \
              OR LOWER({}) LIKE LOWER(?) ESCAPE '\\' \
              OR LOWER({}) LIKE LOWER(?) ESCAPE '\\')",
            e("summary", "TEXT"),
            e("peer", "TEXT"),
            e("dev_id_text", "TEXT")
        ));
        for _ in 0..3 {
            args.push(Box::new(pattern.clone()));
        }
    }
    let arg_refs: Vec<&dyn rusqlite::ToSql> = args
        .iter()
        .map(|a| a.as_ref() as &dyn rusqlite::ToSql)
        .collect();
    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM push_events{where_sql}"),
            rusqlite::params_from_iter(arg_refs.iter().copied()),
            |r| r.get(0),
        )
        .map_err(|_| ApiError::internal("服务器内部错误"))?;

    let select = format!(
        "SELECT {id},{msg},{sub},{code},{dev},{devt},{slot},{peer},{summary},\
         {parse},{recv},{event},{raw} FROM push_events{where_sql} \
         ORDER BY COALESCE({recv},0) DESC, {id} DESC LIMIT ? OFFSET ?",
        id = e("id", "INTEGER"),
        msg = e("msg_type", "INTEGER"),
        sub = e("sub_type", "INTEGER"),
        code = e("code", "INTEGER"),
        dev = e("device_id", "INTEGER"),
        devt = e("dev_id_text", "TEXT"),
        slot = e("slot", "INTEGER"),
        peer = e("peer", "TEXT"),
        summary = e("summary", "TEXT"),
        parse = e("parse_status", "TEXT"),
        recv = e("received_ts", "INTEGER"),
        event = e("event_ts", "INTEGER"),
        raw = e("raw", "TEXT"),
    );
    let offset = (page - 1).saturating_mul(page_size);
    let mut stmt = conn
        .prepare(&select)
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(arg_refs.iter().copied().chain([
                &page_size as &dyn rusqlite::ToSql,
                &offset as &dyn rusqlite::ToSql,
            ])),
            |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                    r.get::<_, Option<i64>>(10)?,
                    r.get::<_, Option<i64>>(11)?,
                    r.get::<_, Option<String>>(12)?,
                ))
            },
        )
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let mut items = Vec::new();
    for row in rows {
        let (
            id,
            msg_type,
            sub_type,
            code,
            device_id,
            dev_id_text,
            slot,
            peer,
            summary,
            parse_status,
            received_ts,
            event_ts,
            raw,
        ) = row.map_err(|_| ApiError::internal("服务器内部错误"))?;
        let msg_type = msg_type.unwrap_or(0);
        // 641/642 summary 防御性脱敏：即便落库 summary 含按键也不回显
        let summary = match msg_type {
            641 => "通话本地按键（内容已脱敏）".to_string(),
            642 => "通话远程按键（内容已脱敏）".to_string(),
            _ => summary.unwrap_or_default(),
        };
        let mut item = json!({
            "id": id.unwrap_or(0),
            "msg_type": msg_type,
            "type": msg_type,
            "sub_type": sub_type,
            "code": code,
            "device_id": device_id,
            "devId": dev_id_text.clone().unwrap_or_default(),
            "dev_id_text": dev_id_text.unwrap_or_default(),
            "slot": slot,
            "peer": peer.unwrap_or_default(),
            "summary": summary,
            "parse_status": parse_status.unwrap_or_default(),
            "received_ts": received_ts.unwrap_or(0),
            "event_ts": event_ts.unwrap_or(0),
        });
        if want_raw {
            let raw_text = raw.unwrap_or_default();
            item["raw"] = match serde_json::from_str::<Value>(&raw_text) {
                Ok(v) => redact_event_raw(msg_type, &v),
                Err(_) => Value::String(crate::devices::redact_sensitive_text(&raw_text)),
            };
        }
        items.push(item);
    }
    Ok(json_ok(envelope(items, total, page, page_size)))
}

/// GET /api/calls?page&page_size&device_id&direction&state[&q&from&to]
/// item 含 duration_secs（未接通/进行中为 0，前端按状态文案区分）。
async fn list_calls(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Response> {
    validate_filters(&q)?;
    let (page, page_size) = paging(&q)?;
    let conn = state.db.lock_conn();
    ensure_tables_conn(&conn).map_err(|_| ApiError::internal("服务器内部错误"))?;

    let mut where_sql = String::from(" WHERE 1=1");
    let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if let Some(device_id) = q_i64(&q, "device_id") {
        where_sql.push_str(" AND device_id=?");
        where_sql.push_str(" AND instance_id<>'' AND instance_id=(SELECT d.instance_id FROM devices d WHERE d.id=call_records.device_id)");
        args.push(Box::new(device_id));
    }
    for key in ["direction", "state"] {
        if let Some(v) = q.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            where_sql.push_str(&format!(" AND {key}=?"));
            args.push(Box::new(v.to_string()));
        }
    }
    if let Some(from) = q_i64(&q, "from") {
        where_sql.push_str(" AND started_ts>=?");
        args.push(Box::new(from));
    }
    if let Some(to) = q_i64(&q, "to") {
        where_sql.push_str(" AND started_ts<=?");
        args.push(Box::new(to));
    }
    let keyword = q.get("q").map(|s| s.trim().to_string()).unwrap_or_default();
    if !keyword.is_empty() {
        let pattern = format!("%{}%", escape_like(&keyword));
        where_sql.push_str(
            " AND (LOWER(COALESCE(peer,'')) LIKE LOWER(?) ESCAPE '\\' \
              OR LOWER(COALESCE(dev_id_text,'')) LIKE LOWER(?) ESCAPE '\\')",
        );
        args.push(Box::new(pattern.clone()));
        args.push(Box::new(pattern));
    }
    let arg_refs: Vec<&dyn rusqlite::ToSql> = args
        .iter()
        .map(|a| a.as_ref() as &dyn rusqlite::ToSql)
        .collect();
    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM call_records{where_sql}"),
            rusqlite::params_from_iter(arg_refs.iter().copied()),
            |r| r.get(0),
        )
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let offset = (page - 1).saturating_mul(page_size);
    let mut stmt = conn
        .prepare(&format!(
            "SELECT id,COALESCE(call_key,''),device_id,COALESCE(dev_id_text,''),\
             COALESCE(direction,''),slot,COALESCE(peer,''),COALESCE(state,''),\
             COALESCE(started_ts,0),COALESCE(answered_ts,0),COALESCE(ended_ts,0),\
             COALESCE(duration_secs,0),COALESCE(last_event_id,0),COALESCE(updated_ts,0) \
             FROM call_records{where_sql} \
             ORDER BY started_ts DESC, id DESC LIMIT ? OFFSET ?"
        ))
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let rows = stmt
        .query_map(
            rusqlite::params_from_iter(arg_refs.iter().copied().chain([
                &page_size as &dyn rusqlite::ToSql,
                &offset as &dyn rusqlite::ToSql,
            ])),
            |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "call_key": r.get::<_, String>(1)?,
                    "device_id": r.get::<_, Option<i64>>(2)?,
                    "devId": r.get::<_, String>(3)?,
                    "dev_id_text": r.get::<_, String>(3)?,
                    "direction": r.get::<_, String>(4)?,
                    "slot": r.get::<_, Option<i64>>(5)?,
                    "peer": r.get::<_, String>(6)?,
                    "state": r.get::<_, String>(7)?,
                    "started_ts": r.get::<_, i64>(8)?,
                    "answered_ts": r.get::<_, i64>(9)?,
                    "ended_ts": r.get::<_, i64>(10)?,
                    "duration_secs": r.get::<_, i64>(11)?,
                    "last_event_id": r.get::<_, i64>(12)?,
                    "updated_ts": r.get::<_, i64>(13)?,
                }))
            },
        )
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|_| ApiError::internal("服务器内部错误"))?);
    }
    Ok(json_ok(envelope(items, total, page, page_size)))
}
