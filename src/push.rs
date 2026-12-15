//! v1.2 A路：设备推送接收核心 + 事件落库 + 心跳。
//!
//! 端点（冻结契约，勿改名）：
//! - `POST /api/push/device`：密钥经 `X-Push-Secret` 头或
//!   `Authorization: Bearer <secret>` 携带（推荐形态）。
//! - `POST /api/push/{secret}`：设备无法自定义头时的路径密钥形态。
//!   **日志风险**：secret 会出现在 URL 中，可能被反代/访问日志/
//!   浏览器历史记录；仅内网使用并定期轮换，能用头就不用路径。
//! - `GET /api/push/device`、`GET /api/push/{secret}`（v5.2.1
//!   P1-9）：设备 HTTP GET 推送形态，鉴权与 POST 完全同口径
//!   （私网来源 + secret 常量时间比较 + 限流）。数据形态按设备
//!   文档两种：①GET+FORM：字段直接作 query 参数附加在配置 URL
//!   后；②GET+JSON：整包 JSON 放入固定参数 `p`（URL 编码）。
//!   设备无法自定义头，故 GET 密钥只能走路径段（推荐，配置 URL
//!   填 `http://<内网主机>/api/push/<secret>`，设备在其后附加
//!   `?devId=...` 或 `?p=...`）或 query 参数 `secret=` /
//!   `push_secret=` / `pushSecret=`（配置 URL 已含 `?secret=`
//!   时设备如何拼接 `?`/`&` 未真机验证，路径形态无此歧义）。
//!   query 密钥在解析后立即从字段表剔除，绝不落 raw/审计/日志；
//!   路径密钥同理不落库。两者都会出现在反代/访问日志的 URL
//!   中（GET query 还含短信正文），仅内网、定期轮换；能用
//!   POST+头就不用 GET。注意：全局登录中间件（routes.rs）须
//!   同步豁免 GET 接收端点（`status` 除外），否则 GET 在到达
//!   本模块前被 401「未登录」拦截（接线点见 v5.2.1 C 路报告）。
//! - `GET /api/push/status`：登录态状态（绝不返回 secret 明文）。
//!
//! 安全模型（设备推送无签名机制，静态推断、未真机验证）：
//! BMPUSHSECRET 未配置 = 接收禁用 404（与未部署无异）；配置后
//! 三道门：来源 IP 须私网/链路本地（loopback 仅
//! BMDEVALLOWLOOPBACK=1 放行，公网 403）+ secret 常量时间比较
//! （错 401）+ 限流 600/60s/IP（platform 限流，fail-closed）。
//! 绝不把接收端暴露公网：伪造 501 可注入假短信/验证码。
//!
//! 响应语义：设备对业务消息失败会指数退避重试（100 回非 2xx 还
//! 可能触发设备重连 WiFi），故鉴权通过后尽量快速 200
//! `{ok:true,duplicate:bool,event_id?}`；解析失败也落库
//! （raw + parse_status=unparsed）回 200，避免重试风暴；仅完全
//! 空体 400、超 64KiB 413、限流 429、DB 故障 500（可重试）
//! 才非 2xx。幂等：dedupe_key UNIQUE，重复投递回 duplicate=true
//! 且不重复触发副作用。
//!
//! 类型分发：998/100 只 touch lastSeen+last_heartbeat_ts
//! （source=heartbeat）不写 push_events 噪音（998 默认 110s，
//! 100 台约 7.8 万条/天）；501 入事件库并调 B 路
//! `inbox_routes::apply_sms_push`（502/503 同函数做发送关联）；
//! 通话 601-623/641/642 与命令应答 401/402 调 C 路
//! `events_routes::apply_call_push`；其余类型只落 push_events。
//! 设备识别：devId 匹配优先，其次来源 IP；识别不到仍落库
//! device_id=NULL（鉴权已过，不丢事件）。
//!
//! 字段柔性解析：JSON 对象为主，兼容 form/query 字段兜底；
//! 别名覆盖冻结清单 + 设备文档真实字段（phNum/smsBd/msgTs/tid
//! 等，静态推断）。未知字段保留在 raw_json，但落库前统一脱敏
//! （v5.2.1 P1-11，`redact_push_value` 为全站同口径入口，
//! 事件 API raw 回显亦走它）：token/password/secret 类键整体
//! 打码；IMSI/ICCID/IMEI/msIsdn（含 sim{N}_ 前缀形态）保留
//! 尾 4；smsVCode 整体打码；402 `val` 等字符串内嵌 JSON 递归
//! 脱敏后回写字符串；任意字符串中 `imsi=...`/`"iccid":"..."`
//! 键锚定形态打码。短信正文（smsBd/content 等）不做文本级
//! 打码——正文含验证码数字是收件箱本职，不误伤。641/642 按键
//! 内容 key/dtmf/digits 等打码，不存明文。
//!
//! 501 幂等（v5.2.1 P1-10）：键含 smsMD5 + 归一化号码 + 卡槽
//! + 短信时间（smsTs/devSmsTs 精确值，缺失时 msgTs 小时桶）
//! + 正文哈希。同 MD5 异号码/异卡槽/不同时间的真实新短信
//! 不再被吞；设备原样重推（字段不变）仍判重。

use crate::auth;
use crate::db::{now_ts, PushEventInsert};
use crate::devices::redact_sensitive_text;
use crate::error::ApiError;
use crate::platform;
use crate::AppState;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Map, Value};
use sha2::Digest;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

/// 推送体上限 64KiB（短信/状态推送远小于此；超限 413）。
pub const PUSH_BODY_LIMIT: usize = 64 * 1024;
/// 限流：600 次/60s/IP（100 台同 NAT 出口 998 约 55 次/60s，
/// 留足突发余量；防伪造灌库）。
pub const PUSH_RATE_LIMIT: i64 = 600;
pub const PUSH_RATE_PERIOD_SECS: i64 = 60;

/// 推送事件（A/B/C 三路冻结结构）：A 路落库后组装，B 路
/// `apply_sms_push(state, &event)` / C 路
/// `apply_call_push(state, &event)` 消费。raw 为脱敏后解析对象
/// （unparsed 时为 {"_raw": "..."}）。
#[derive(Clone, Debug, Default)]
pub struct PushEvent {
    pub id: i64,
    /// 消息号，0=未识别/解析失败（C 路 EvView 适配假设 i64）
    pub msg_type: i64,
    pub sub_type: Option<i64>,
    pub code: Option<i64>,
    pub device_id: Option<i64>,
    pub dev_id_text: String,
    /// dev_id_text 别名（C 路 EvView 适配假设字段名 dev_id）
    pub dev_id: String,
    pub instance_id: String,
    pub summary: String,
    pub slot: Option<i64>,
    pub peer: String,
    pub content: String,
    pub raw: Value,
    pub parse_status: String,
    pub source_ip: String,
    pub received_ts: i64,
    pub event_ts: i64,
}

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        // GET 与 POST 同 handler 同鉴权（P1-9）；status 为静态段，
        // 优先于 {secret} 参数段匹配，不会被当密钥吞掉。
        .route("/api/push/device", post(push_device).get(push_device))
        .route(
            "/api/push/{secret}",
            post(push_path_secret).get(push_path_secret),
        )
        .route("/api/push/status", get(push_status))
        .layer(DefaultBodyLimit::max(PUSH_BODY_LIMIT))
}

/// 来源 IP 是否允许推送（纯函数，可测）：私网/链路本地放行，
/// loopback 仅 allow_loopback（BMDEVALLOWLOOPBACK=1 开发/mock），
/// 公网/未指定/组播/广播拒绝。含 CGNAT 100.64/10（Tailscale
/// 等组网地址，设备经组网推送的现实路径）；IPv4-mapped IPv6
/// 先解包再判定。
pub fn source_allowed(ip: IpAddr, allow_loopback: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_loopback() {
                return allow_loopback;
            }
            if v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast() {
                return false;
            }
            if v4.is_private() || v4.is_link_local() {
                return true;
            }
            let o = v4.octets();
            // 100.64.0.0/10 CGNAT / Tailscale
            o[0] == 100 && (64..=127).contains(&o[1])
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return source_allowed(IpAddr::V4(v4), allow_loopback);
            }
            if v6.is_loopback() {
                return allow_loopback;
            }
            if v6.is_unspecified() || v6.is_multicast() {
                return false;
            }
            let seg = v6.segments();
            // fc00::/7 唯一本地、fe80::/10 链路本地
            (seg[0] & 0xfe00) == 0xfc00 || (seg[0] & 0xffc0) == 0xfe80
        }
    }
}

/// secret 常量时间比较：先 SHA-256 再 ct 比较，长度差异不泄漏
/// 时序（auth::ct_eq 对异长切片会短路）。
fn secret_matches(provided: &str, expected: &str) -> bool {
    if expected.is_empty() || provided.is_empty() {
        return false;
    }
    let a = auth::hex_encode(&sha2::Sha256::digest(provided.as_bytes()));
    let b = auth::hex_encode(&sha2::Sha256::digest(expected.as_bytes()));
    auth::ct_eq(&a, &b)
}

/// query 密钥参数名（GET 形态设备无法自定义头时的备选携带方式；
/// 路径段形态优先，见模块头）。解析后立即从字段表剔除，
/// 绝不进入 raw_json/审计/日志。
const QUERY_SECRET_KEYS: [&str; 3] = ["secret", "push_secret", "pushSecret"];

fn provided_secrets(
    headers: &HeaderMap,
    path_secret: Option<&str>,
    query_secrets: &[String],
) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(s) = path_secret {
        if !s.is_empty() {
            out.push(s.to_string());
        }
    }
    out.extend(query_secrets.iter().cloned());
    if let Some(v) = headers.get("x-push-secret").and_then(|v| v.to_str().ok()) {
        let v = v.trim();
        if !v.is_empty() {
            out.push(v.to_string());
        }
    }
    if let Some(v) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let v = v.trim();
        // Bearer 前缀大小写不敏感
        if v.len() > 7 && v[..7].eq_ignore_ascii_case("bearer ") {
            let t = v[7..].trim();
            if !t.is_empty() {
                out.push(t.to_string());
            }
        }
    }
    out
}

fn ok_response(duplicate: bool, event_id: Option<i64>) -> Response {
    let mut body = json!({ "ok": true, "duplicate": duplicate });
    if let Some(id) = event_id {
        body["event_id"] = json!(id);
    }
    (StatusCode::OK, Json(body)).into_response()
}

async fn push_device(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Bytes,
) -> Response {
    handle_push(&state, addr, &headers, None, uri.query(), &body)
}

async fn push_path_secret(
    State(state): State<Arc<AppState>>,
    Path(secret): Path<String>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Bytes,
) -> Response {
    handle_push(&state, addr, &headers, Some(&secret), uri.query(), &body)
}

fn handle_push(
    state: &AppState,
    addr: SocketAddr,
    headers: &HeaderMap,
    path_secret: Option<&str>,
    query: Option<&str>,
    body: &Bytes,
) -> Response {
    // 1) 未配置 secret：推送禁用 404（不泄漏端点存在性细节）
    let expected = &state.config.push_secret;
    if expected.is_empty() {
        return ApiError::not_found("接口不存在").into_response();
    }
    // 2) 来源 IP 门（ConnectInfo 由 main.rs into_make_service_
    //    with_connect_info 注入，与 login 同口径）
    let source_ip = addr.ip();
    if !source_allowed(source_ip, state.config.dev_allow_loopback) {
        return ApiError::forbidden("推送来源不在允许网段").into_response();
    }
    let source_ip_text = source_ip.to_string();
    // 3) 限流（fail-closed：DB 异常 500 不放行）
    match platform::rate_check_and_add(
        state,
        "push_ip",
        &source_ip_text,
        PUSH_RATE_LIMIT,
        PUSH_RATE_PERIOD_SECS,
    ) {
        Ok(true) => {}
        Ok(false) => {
            return ApiError::too_many_requests("推送过于频繁，请稍后再试").into_response()
        }
        Err(_) => return ApiError::internal("服务器内部错误").into_response(),
    }
    // 4) query 解析 + 密钥参数剔除（先于鉴权与落库：密钥只参与
    //    比较，永不进入字段表/raw/审计/日志）
    let mut query_fields = parse_query_fields(query);
    let mut query_secrets: Vec<String> = Vec::new();
    for key in QUERY_SECRET_KEYS {
        if let Some(Value::String(s)) = query_fields.remove(key) {
            let s = s.trim().to_string();
            if !s.is_empty() {
                query_secrets.push(s);
            }
        }
    }
    // 5) secret 常量时间比较（任一携带形态命中即过）
    let provided = provided_secrets(headers, path_secret, &query_secrets);
    if !provided.iter().any(|p| secret_matches(p, expected)) {
        return ApiError::unauthorized("推送密钥错误").into_response();
    }
    // 6) 体上限（DefaultBodyLimit 已挡，此为双保险）+ 空体
    if body.len() > PUSH_BODY_LIMIT {
        return ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "推送体过大").into_response();
    }
    if body.iter().all(|b| b.is_ascii_whitespace()) && query_fields.is_empty() {
        return ApiError::bad_request("推送体为空").into_response();
    }

    let received_ts = now_ts();
    let parsed = parse_payload(body, &query_fields);
    let fields = &parsed.fields;
    let msg_type = get_i64(
        fields,
        &["type", "msgType", "msgId", "messageType", "msg_type"],
    );
    let sub_type = get_i64(fields, &["subType", "sub_type", "subtype"]);
    let code = get_i64(fields, &["code"]);
    let dev_id_text = truncate_chars(
        &get_string(fields, &["devId", "deviceId", "device_id", "dev_id"]),
        128,
    );
    let slot = get_slot(fields);
    let peer = truncate_chars(
        &get_string(
            fields,
            &[
                "phNum",
                "phone",
                "peer",
                "from",
                "to",
                "number",
                "phoneNumber",
                "caller",
                "callee",
            ],
        ),
        64,
    );
    let content = if matches!(msg_type, Some(641) | Some(642)) {
        // 按键内容不存明文：content 恒空，raw 已打码
        String::new()
    } else {
        truncate_chars(
            &get_string(
                fields,
                &["content", "text", "message", "smsBd", "smsBody", "body"],
            ),
            4000,
        )
    };
    let event_ts = get_event_ts(fields);

    // 设备识别：devId 优先，其次来源 IP；识别不到仍落库
    let (device_id, instance_id) =
        match state.db.find_device_for_push(&dev_id_text, &source_ip_text) {
            Ok(Some((id, inst))) => (Some(id), inst),
            Ok(None) => (None, String::new()),
            Err(_) => return ApiError::internal("服务器内部错误").into_response(),
        };

    // 998/100 心跳：只 touch，不写事件噪音
    if matches!(msg_type, Some(998) | Some(100)) {
        if let Some(id) = device_id {
            let _ = state.db.touch_with_source(id, received_ts, "heartbeat");
        }
        return ok_response(false, None);
    }

    let raw_redacted = redact_push_value(&parsed.raw_value, msg_type);
    let raw_json = raw_redacted.to_string();
    let summary = if msg_type == Some(209) {
        let (note, title, _) = sim_issue(fields.get("note"));
        match note {
            Some(n) => format!("209 SIM错误 · {title}（note={n}）"),
            None => summarize(msg_type, &peer),
        }
    } else {
        summarize(msg_type, &peer)
    };
    let dedupe_key = dedupe_key(
        fields,
        msg_type,
        sub_type,
        code,
        &dev_id_text,
        slot,
        &peer,
        &content,
        event_ts,
        &raw_json,
        &source_ip_text,
        &parsed.parse_status,
    );
    let insert = PushEventInsert {
        dedupe_key,
        msg_type,
        sub_type,
        code,
        device_id,
        dev_id_text: dev_id_text.clone(),
        instance_id: instance_id.clone(),
        slot,
        peer: peer.clone(),
        summary,
        raw_json,
        parse_status: parsed.parse_status.clone(),
        source_ip: source_ip_text.clone(),
        received_ts,
        event_ts,
    };
    let (event_id, duplicate) =
        match state
            .db
            .store_push(&insert, &content, state.config.push_retention_days)
        {
            Ok(v) => v,
            Err(e) => {
                eprintln!("push event insert failed: {e}");
                return ApiError::internal("服务器内部错误").into_response();
            }
        };
    // 任意已鉴权推送都证明设备活着：刷新 lastSeen（不改来源标记）
    if let Some(id) = device_id {
        let _ = state.db.touch_with_source(id, received_ts, "");
    }
    if duplicate {
        return ok_response(true, Some(event_id));
    }
    // 501 已和 push_events 在同一事务中入箱。
    // 副作用接线（B/C 路）：失败只记日志仍回 200——事件已落库可
    // 重放，回非 2xx 只会触发设备重试风暴且 dedupe 会挡住重放。
    let event = PushEvent {
        id: event_id,
        msg_type: msg_type.unwrap_or(0),
        sub_type,
        code,
        device_id,
        dev_id: dev_id_text.clone(),
        dev_id_text,
        instance_id,
        summary: insert.summary.clone(),
        slot,
        peer,
        content,
        raw: raw_redacted,
        parse_status: parsed.parse_status,
        source_ip: source_ip_text,
        received_ts,
        event_ts,
    };
    // 402 双路：events 做通话应答关联；inbox 捕获 sendsms
    // （subType=16）val 中的送达 ID 落 sms_sent_mr，供 503
    // 精确关联（502 未启用时这是唯一 mr 来源，见 P1-12）。
    let mut side_effects: Vec<Result<(), String>> = Vec::new();
    match msg_type {
        Some(501) | Some(502) | Some(503) => {
            side_effects.push(crate::inbox_routes::apply_sms_push(state, &event))
        }
        Some(402) => {
            side_effects.push(crate::events_routes::apply_call_push(state, &event));
            side_effects.push(crate::inbox_routes::apply_sms_push(state, &event));
        }
        Some(401) | Some(601) | Some(602) | Some(603) | Some(620) | Some(621) | Some(622)
        | Some(623) | Some(641) | Some(642) => {
            side_effects.push(crate::events_routes::apply_call_push(state, &event))
        }
        _ => {}
    }
    for effect in side_effects {
        if let Err(e) = effect {
            eprintln!(
                "push side effect failed: type={:?} event_id={} err={}",
                msg_type, event_id, e
            );
        }
    }
    ok_response(false, Some(event_id))
}

/// GET /api/push/status（登录态，中间件把关）：绝不返回 secret。
async fn push_status(State(state): State<Arc<AppState>>) -> Response {
    let (event_count, inbox_unread, last_received_ts) = match state.db.push_status_counts() {
        Ok(v) => v,
        Err(_) => return ApiError::internal("服务器内部错误").into_response(),
    };
    let configured = !state.config.push_secret.is_empty();
    (
        StatusCode::OK,
        Json(json!({
            "enabled": configured,
            "secret_configured": configured,
            "endpoint": "/api/push/device",
            "path_endpoint_template": "/api/push/{secret}",
            // GET 形态（P1-9）：与 POST 同路径同鉴权，设备配置
            // URL 填 path 形态、字段由设备以 query 附加。
            "get_endpoint": "/api/push/device",
            "get_path_endpoint_template": "/api/push/{secret}",
            "heartbeat_window_secs": state.config.heartbeat_window_secs,
            "retention_days": state.config.push_retention_days,
            "event_count": event_count,
            "inbox_unread": inbox_unread,
            "last_received_ts": last_received_ts,
        })),
    )
        .into_response()
}

// ---------- 柔性解析 ----------

struct ParsedPayload {
    /// 字段表（JSON 对象或 form/query 归一为字符串值对象）
    fields: Map<String, Value>,
    /// 待脱敏的原始值（对象或 {"_raw": ...}）
    raw_value: Value,
    /// ok / form / query / unparsed
    parse_status: String,
}

/// 解包 `p` 参数（设备 GET+JSON 形态：整包 JSON 放固定参数 p，
/// URL 编码后到达；POST form 的 p 同理宽容处理）。p 值能解析为
/// JSON 对象时其字段并入字段表（已有字段优先）且 p 本身剔除；
/// 解析不了（如 AES 密文形态）原样保留，按未识别字段落库。
fn unwrap_p_param(fields: &mut Map<String, Value>) {
    let Some(Value::String(p)) = fields.get("p").cloned() else {
        return;
    };
    if let Ok(Value::Object(inner)) = serde_json::from_str::<Value>(p.trim()) {
        fields.remove("p");
        for (k, v) in inner {
            fields.entry(k).or_insert(v);
        }
    }
}

fn parse_payload(body: &[u8], query_fields: &Map<String, Value>) -> ParsedPayload {
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim();
    if !trimmed.is_empty() {
        // JSON 对象为主
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
            let mut fields = map;
            merge_missing(&mut fields, query_fields);
            unwrap_p_param(&mut fields);
            let raw_value = Value::Object(fields.clone());
            return ParsedPayload {
                fields,
                raw_value,
                parse_status: "ok".to_string(),
            };
        }
        // form 兜底：k=v&k=v 形态
        if let Some(mut fields) = parse_form_fields(trimmed) {
            merge_missing(&mut fields, query_fields);
            unwrap_p_param(&mut fields);
            let raw_value = Value::Object(fields.clone());
            return ParsedPayload {
                fields,
                raw_value,
                parse_status: "form".to_string(),
            };
        }
        // 解析失败：存 raw（脱敏截断）仍 200，字段可由 query 兜底
        let raw_text = truncate_chars(&redact_embedded_text(trimmed), 8192);
        let mut raw_obj = Map::new();
        raw_obj.insert("_raw".to_string(), Value::String(raw_text));
        let mut fields = query_fields.clone();
        unwrap_p_param(&mut fields);
        return ParsedPayload {
            fields,
            raw_value: Value::Object(raw_obj),
            parse_status: "unparsed".to_string(),
        };
    }
    // 空体 + query 字段（GET 形态主路径：FORM 直参或 p=JSON）
    let mut fields = query_fields.clone();
    unwrap_p_param(&mut fields);
    let raw_value = Value::Object(fields.clone());
    ParsedPayload {
        fields,
        raw_value,
        parse_status: "query".to_string(),
    }
}

fn merge_missing(fields: &mut Map<String, Value>, extra: &Map<String, Value>) {
    for (k, v) in extra {
        fields.entry(k.clone()).or_insert_with(|| v.clone());
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_kv_fields(s: &str) -> Map<String, Value> {
    let mut map = Map::new();
    for pair in s.split('&') {
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=') {
            let k = percent_decode(k.trim());
            if k.is_empty() {
                continue;
            }
            let v = Value::String(percent_decode(v));
            // 同名参数重复出现（如长短信 smsBdFrag 多片段）合并
            // 为数组，不再后值覆盖前值丢片段。
            match map.remove(&k) {
                None => {
                    map.insert(k, v);
                }
                Some(Value::Array(mut items)) => {
                    items.push(v);
                    map.insert(k, Value::Array(items));
                }
                Some(prev) => {
                    map.insert(k, Value::Array(vec![prev, v]));
                }
            }
        }
    }
    map
}

fn parse_query_fields(query: Option<&str>) -> Map<String, Value> {
    match query {
        Some(q) if !q.trim().is_empty() => parse_kv_fields(q),
        _ => Map::new(),
    }
}

/// form 判定：至少一对 k=v 且键为标识符形态，避免把任意含 '='
/// 的垃圾文本误判为 form（误判也无害，仍落库；此处求准）。
fn parse_form_fields(s: &str) -> Option<Map<String, Value>> {
    if !s.contains('=') {
        return None;
    }
    let map = parse_kv_fields(s);
    let plausible = map.keys().any(|k| {
        !k.is_empty()
            && k.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    });
    if plausible && !map.is_empty() {
        Some(map)
    } else {
        None
    }
}

fn get_string(fields: &Map<String, Value>, aliases: &[&str]) -> String {
    for key in aliases {
        match fields.get(*key) {
            Some(Value::String(s)) if !s.trim().is_empty() => return s.trim().to_string(),
            Some(Value::Number(n)) => return n.to_string(),
            _ => {}
        }
    }
    String::new()
}

fn get_i64(fields: &Map<String, Value>, aliases: &[&str]) -> Option<i64> {
    for key in aliases {
        match fields.get(*key) {
            Some(Value::Number(n)) => {
                if let Some(v) = n.as_i64() {
                    return Some(v);
                }
                if let Some(v) = n.as_f64() {
                    return Some(v as i64);
                }
            }
            Some(Value::String(s)) => {
                if let Ok(v) = s.trim().parse::<i64>() {
                    return Some(v);
                }
                if let Ok(v) = s.trim().parse::<f64>() {
                    return Some(v as i64);
                }
            }
            _ => {}
        }
    }
    None
}

/// slot/sim/sid：整数直取；"sim1"/"SIM2" 取尾数字；范围 0..=8。
fn get_slot(fields: &Map<String, Value>) -> Option<i64> {
    if let Some(v) = get_i64(fields, &["slot", "sid", "simSlot", "slotId"]) {
        return (0..=8).contains(&v).then_some(v);
    }
    let raw = get_string(fields, &["sim", "slot"]);
    let digit = raw.chars().rev().find(|c| c.is_ascii_digit())?;
    let v = digit.to_digit(10)? as i64;
    (0..=8).contains(&v).then_some(v)
}

/// 事件时间：msgTs/timestamp/time/smsTs 等；毫秒自动折秒；
/// 非数字（日期字符串等）回 0（以 received_ts 为准，不猜时区）。
fn get_event_ts(fields: &Map<String, Value>) -> i64 {
    let v = get_i64(
        fields,
        &[
            "msgTs",
            "timestamp",
            "time",
            "ts",
            "eventTs",
            "smsTs",
            "devSmsTs",
            "telStartTs",
        ],
    )
    .unwrap_or(0);
    if v <= 0 {
        0
    } else if v > 10_000_000_000 {
        v / 1000
    } else {
        v
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

/// 设备推送手册《209 - SIM卡错误》。note 与命令响应 code 含义不同。
/// 固件可能以表单字符串或 JSON 数字上报。仅提取短数字代码，不回显任意文本。
pub(crate) fn sim_issue(note: Option<&Value>) -> (Option<u16>, &'static str, &'static str) {
    let number = match note {
        Some(Value::String(s)) => {
            let s = s.trim();
            if s.len() <= 5 && s.bytes().all(|c| c.is_ascii_digit()) {
                s.parse::<u16>().ok()
            } else {
                None
            }
        }
        Some(Value::Number(n)) => n.as_u64().and_then(|v| v.try_into().ok()),
        _ => None,
    };
    let (title, hint) = match number {
        Some(1) => ("PIN/PUK 锁定", "需要人工处理，请联系运营商确认解锁方式。"),
        Some(2) => ("受限服务", "网络拒绝了该卡。请向运营商核实欠费、停机或服务限制。"),
        Some(3) => ("注册超时", "该卡长时间无法注册网络，请检查当地信号覆盖和网络状态。"),
        Some(4) => ("卡槽自动重启通知", "设备已尝试重启卡槽。请关注后续状态，避免重复重启。"),
        Some(5) => ("网络注册异常告警", "设备发现连续注册异常，正在自动处理。请关注后续状态。"),
        Some(6) => ("持续异常每小时提醒", "自动恢复未奏效，请人工检查 SIM 卡和信号环境。"),
        Some(99) => ("未知错误", "设备未能识别错误原因，请核对设备日志。"),
        Some(_) => ("未识别的错误码", "请按设备固件版本核对日志和错误码。"),
        None => ("缺少有效错误码", "请检查设备日志，尚无法判断异常原因。"),
    };
    (number, title, hint)
}

fn summarize(msg_type: Option<i64>, peer: &str) -> String {
    let label = match msg_type {
        Some(100) => "WiFi已联网",
        Some(101) => "SIM1已联网",
        Some(102) => "SIM2已联网",
        Some(202) => "SIM基站注册",
        Some(203) => "SIM IMSI上报",
        Some(204) => "SIM已就绪",
        Some(205) => "SIM已弹出",
        Some(209) => "SIM错误",
        Some(301) => "通讯模组异常",
        Some(401) => "命令已收到",
        Some(402) => "命令已处理",
        Some(501) => "新短信",
        Some(502) => "外发短信成功",
        Some(503) => "短信送达报告",
        Some(601) => "来电振铃",
        Some(602) => "来电接通",
        Some(603) => "来电挂断",
        Some(620) => "去电拨号",
        Some(621) => "去电振铃",
        Some(622) => "去电接通",
        Some(623) => "去电挂断",
        Some(641) => "通话本地按键",
        Some(642) => "通话远程按键",
        Some(683) => "AMR播放成功",
        Some(685) => "AMR播放结束",
        Some(687) => "TTS播放成功",
        Some(689) => "TTS播放结束",
        Some(695) => "录音上报成功",
        Some(696) => "录音上报失败",
        Some(998) => "设备PING",
        Some(t) => return truncate_chars(&format!("{t} 推送"), 200),
        None => return "未识别推送".to_string(),
    };
    let t = msg_type.unwrap_or(0);
    if peer.is_empty() {
        format!("{t} {label}")
    } else {
        truncate_chars(&format!("{t} {label} {peer}"), 200)
    }
}

fn sha256_hex(s: &str) -> String {
    auth::hex_encode(&sha2::Sha256::digest(s.as_bytes()))
}

/// 号码归一化（幂等/关联共用口径）：只留数字，去 0086/86
/// 国家码前缀（11 位手机号形态时）。
pub fn normalize_peer(raw: &str) -> String {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    for prefix in ["0086", "86"] {
        if let Some(rest) = digits.strip_prefix(prefix) {
            if rest.len() == 11 {
                return rest.to_string();
            }
        }
    }
    digits
}

/// 501 短信时间锚点：smsTs（SC 时间）/devSmsTs（设备接收时间）
/// 为短信自身属性、重推不变，取精确值；都缺失/为 0 时退
/// msgTs/event_ts 的小时桶（重推间隔封顶 32s，桶内同键；
/// 跨桶边界重推至多多入一条，优于吞真实新短信）。
fn sms_time_anchor(fields: &Map<String, Value>, event_ts: i64) -> String {
    for key in ["smsTs", "devSmsTs"] {
        if let Some(v) = get_i64(fields, &[key]) {
            let v = if v > 10_000_000_000 { v / 1000 } else { v };
            if v > 0 {
                return format!("t{v}");
            }
        }
    }
    if event_ts > 0 {
        format!("h{}", event_ts / 3600)
    } else {
        "t0".to_string()
    }
}

/// 幂等键：501 用 smsMD5+号码+卡槽+短信时间+正文哈希组合
/// （P1-10：同 MD5 异号码/异卡槽/不同时间不吞；原样重推
/// 字段不变仍判重。无 MD5 时同组合去掉 MD5 项）；带 tid 的
/// 消息用 type+dev+tid+event_ts；其余用脱敏 raw 全文哈希
/// （精确重试判重）；unparsed 用来源+raw 哈希防重试风暴灌库。
/// 注：键格式与 v5.2.0 不同，升级前已落库短信若在升级后被
/// 设备重推会多入一条（一次性），不吞新短信优先。
#[allow(clippy::too_many_arguments)]
fn dedupe_key(
    fields: &Map<String, Value>,
    msg_type: Option<i64>,
    sub_type: Option<i64>,
    code: Option<i64>,
    dev_id_text: &str,
    slot: Option<i64>,
    peer: &str,
    content: &str,
    event_ts: i64,
    raw_json: &str,
    source_ip: &str,
    parse_status: &str,
) -> String {
    if parse_status == "unparsed" {
        return format!(
            "unparsed:{}",
            sha256_hex(&format!("{source_ip}|{raw_json}"))
        );
    }
    if msg_type == Some(501) {
        let md5 = get_string(fields, &["smsMD5", "md5", "smsMd5"]).to_ascii_lowercase();
        return format!(
            "501:{}",
            sha256_hex(&format!(
                "{dev_id_text}|{md5}|{}|{}|{}|{}",
                normalize_peer(peer),
                slot.unwrap_or(-1),
                sms_time_anchor(fields, event_ts),
                sha256_hex(content),
            ))
        );
    }
    let tid = get_string(fields, &["tid", "msgTid", "requestId", "request_id"]);
    // 相同 tid 的长短信可能在同一秒收到多个不同分段的送达报告。
    if !tid.is_empty() && msg_type != Some(503) {
        return format!(
            "{}:{}",
            msg_type.unwrap_or(0),
            sha256_hex(&format!(
                "{dev_id_text}|{tid}|{event_ts}|{}|{}",
                sub_type.unwrap_or(-1),
                code.unwrap_or(-1)
            ))
        );
    }
    format!(
        "{}:{}",
        msg_type.unwrap_or(0),
        sha256_hex(&format!("{dev_id_text}|{raw_json}"))
    )
}

/// 键名归一化：小写并去掉 `_`/`-`，使 iccId/iccid/icc_id、
/// msIsdn/msisdn、smsVCode/sms_vcode 同口径命中。
fn norm_key(k: &str) -> String {
    k.chars()
        .filter(|c| !matches!(c, '_' | '-'))
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 标识类敏感键（IMSI/ICCID/IMEI/本机号码，含 sim{N}_ 前缀
/// 形态）：落库/回显只保留尾 4。
fn is_identifier_key(k: &str) -> bool {
    let nk = norm_key(k);
    nk.contains("imsi") || nk.contains("iccid") || nk.contains("imei") || nk.contains("msisdn")
}

/// 验证码类键：整体打码（4-6 位，保留尾 4 等于明文）。
fn is_vcode_key(k: &str) -> bool {
    let nk = norm_key(k);
    nk.contains("smsvcode") || nk == "vcode" || nk.ends_with("verifycode")
}

fn mask_tail4(value: &Value) -> String {
    let s = match value {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => return "***".to_string(),
    };
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 4 {
        "****".to_string()
    } else {
        format!(
            "****{}",
            chars[chars.len() - 4..].iter().collect::<String>()
        )
    }
}

/// 短信正文类键：正文是收件箱本职内容（含验证码数字），
/// 不做文本级打码，避免误伤；字段级敏感键仍按上规则处理。
fn is_body_key(k: &str) -> bool {
    matches!(
        norm_key(k).as_str(),
        "smsbd" | "smsbody" | "content" | "text" | "message" | "body"
    )
}

/// 文本内嵌敏感键值打码（键锚定，不碰无键名的普通数字/正文）：
/// 覆盖 `imsi=4600...`、`"iccId":"8986..."`、`msIsdn: +86...`
/// 等形态；先走 devices 通用脱敏（token/password/Bearer），
/// 再补标识/验证码键。用于 402 val 非 JSON 字符串、unparsed
/// raw、事件 raw 回显等一切字符串落库/回显路径。
pub fn redact_embedded_text(input: &str) -> String {
    let mut out = redact_sensitive_text(input);
    // 长键优先，避免 iccid 被 icc 类短键截断（此处均为全名）。
    for key in ["smsvcode", "msisdn", "iccid", "imsi", "imei", "vcode"] {
        out = mask_key_anchored(&out, key);
    }
    out
}

/// 把文本中 `key` 后紧跟 `=`/`:`（可带引号/空白）的值打码：
/// 标识类保留尾 4，验证码类整体 `***`。值取连续的
/// [0-9A-Za-z+*] 串（ICCID 可含字母），引号/分隔符即停。
fn mask_key_anchored(input: &str, key: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        // 键名前须非字母（或串首），避免误伤含键名的词；
        // 允许 sim1_imsi= 这类下划线/数字前缀形态命中。
        let boundary = i == 0 || !bytes[i - 1].is_ascii_alphabetic();
        if boundary && lower[i..].starts_with(key) {
            let mut j = i + key.len();
            // 键后可跟引号/空白，再须是 = 或 :
            while j < input.len() && matches!(bytes[j], b'"' | b'\'' | b' ' | b'\t') {
                j += 1;
            }
            if j < input.len() && matches!(bytes[j], b'=' | b':') {
                j += 1;
                while j < input.len() && matches!(bytes[j], b'"' | b'\'' | b' ' | b'\t') {
                    j += 1;
                }
                let start = j;
                while j < input.len()
                    && matches!(bytes[j], b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'+' | b'*')
                {
                    j += 1;
                }
                if j > start {
                    out.push_str(&input[i..start]);
                    let val = &input[start..j];
                    if key.contains("vcode") {
                        out.push_str("***");
                    } else {
                        out.push_str(&mask_tail4(&Value::String(val.to_string())));
                    }
                    i = j;
                    continue;
                }
            }
        }
        // 按 char 推进，避免切碎多字节字符
        let ch_len = input[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&input[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// raw 脱敏（落库与回显同口径，全站唯一入口）：递归处理——
/// token/password/secret 类键与 smsVCode 整体打码；
/// IMSI/ICCID/IMEI/msIsdn 保留尾 4；641/642 按键类键打码；
/// 字符串值若为内嵌 JSON（402 val 等）递归脱敏后回写字符串，
/// 否则键锚定文本打码；短信正文类键原样保留。
pub fn redact_push_value(value: &Value, msg_type: Option<i64>) -> Value {
    redact_value_inner(value, msg_type, false)
}

fn redact_value_inner(value: &Value, msg_type: Option<i64>, is_body: bool) -> Value {
    let keypress = matches!(msg_type, Some(641) | Some(642));
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    if is_sensitive_push_key(k)
                        || is_vcode_key(k)
                        || (keypress && is_keypress_key(k))
                    {
                        (k.clone(), Value::String("***".to_string()))
                    } else if is_identifier_key(k) {
                        (k.clone(), Value::String(mask_tail4(v)))
                    } else {
                        (k.clone(), redact_value_inner(v, msg_type, is_body_key(k)))
                    }
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| redact_value_inner(v, msg_type, is_body))
                .collect(),
        ),
        Value::String(s) => {
            if is_body {
                return Value::String(s.clone());
            }
            let trimmed = s.trim();
            // 内嵌 JSON 字符串（402 val 的 JSON 形态）：递归脱敏
            if (trimmed.starts_with('{') || trimmed.starts_with('[')) && trimmed.len() > 1 {
                if let Ok(inner) = serde_json::from_str::<Value>(trimmed) {
                    if inner.is_object() || inner.is_array() {
                        return Value::String(
                            redact_value_inner(&inner, msg_type, false).to_string(),
                        );
                    }
                }
            }
            Value::String(redact_embedded_text(s))
        }
        other => other.clone(),
    }
}

fn is_sensitive_push_key(k: &str) -> bool {
    let lk = k.to_ascii_lowercase();
    // key/iv 精确命中：402 setaes/askaes val 内嵌 JSON 的
    // AES key/iv（设备本应回掩码，落库不信任上游已掩码）。
    lk == "key"
        || lk == "iv"
        || lk.contains("token")
        || lk.contains("password")
        || lk.contains("passwd")
        || lk.contains("secret")
        || lk == "authorization"
        || lk.contains("api_key")
        || lk.contains("apikey")
}

fn is_keypress_key(k: &str) -> bool {
    let lk = k.to_ascii_lowercase();
    matches!(
        lk.as_str(),
        "key"
            | "dtmf"
            | "digits"
            | "digit"
            | "keypress"
            | "key_press"
            | "telkeypress"
            | "telkeypressts"
            | "pressed"
            | "note"
    ) || lk.contains("dtmf")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn sim_209_note_supports_json_form_and_unknown_firmware() {
        for (n, expected) in [
            (1, "PIN/PUK 锁定"), (2, "受限服务"), (3, "注册超时"),
            (4, "卡槽自动重启通知"), (5, "网络注册异常告警"),
            (6, "持续异常每小时提醒"), (99, "未知错误"), (42, "未识别的错误码"),
        ] {
            let (code, title, hint) = sim_issue(Some(&json!(n)));
            assert_eq!(code, Some(n));
            assert_eq!(title, expected);
            assert!(!hint.is_empty());
            assert_eq!(sim_issue(Some(&json!(n.to_string()))), (code, title, hint));
        }
        for value in [json!("text"), json!(1.5), json!(-1), json!(true), json!({"note": 1})] {
            assert_eq!(sim_issue(Some(&value)), sim_issue(None));
        }
    }

    #[test]
    fn source_allowed_private_only() {
        for ip in [
            "192.168.1.10",
            "10.0.0.5",
            "172.16.3.4",
            "169.254.1.2",
            "100.64.1.2",
            "100.127.255.1",
        ] {
            assert!(source_allowed(ip.parse().unwrap(), false), "{ip}");
        }
        for ip in ["8.8.8.8", "1.2.3.4", "100.128.0.1", "172.32.0.1", "0.0.0.0"] {
            assert!(!source_allowed(ip.parse().unwrap(), false), "{ip}");
        }
        assert!(!source_allowed(IpAddr::V4(Ipv4Addr::LOCALHOST), false));
        assert!(source_allowed(IpAddr::V4(Ipv4Addr::LOCALHOST), true));
        assert!(source_allowed(
            "fd00::1".parse::<Ipv6Addr>().unwrap().into(),
            false
        ));
        assert!(source_allowed(
            "fe80::1".parse::<Ipv6Addr>().unwrap().into(),
            false
        ));
        assert!(!source_allowed(
            "2606:4700:4700::1111".parse::<Ipv6Addr>().unwrap().into(),
            false
        ));
        assert!(!source_allowed(IpAddr::V6(Ipv6Addr::LOCALHOST), false));
        assert!(source_allowed(IpAddr::V6(Ipv6Addr::LOCALHOST), true));
        // IPv4-mapped
        assert!(source_allowed(
            "::ffff:192.168.1.10".parse::<Ipv6Addr>().unwrap().into(),
            false
        ));
        assert!(!source_allowed(
            "::ffff:8.8.8.8".parse::<Ipv6Addr>().unwrap().into(),
            false
        ));
    }

    #[test]
    fn secret_compare() {
        assert!(secret_matches("abc123", "abc123"));
        assert!(!secret_matches("abc124", "abc123"));
        assert!(!secret_matches("", "abc123"));
        assert!(!secret_matches("abc123", ""));
    }

    #[test]
    fn parse_flexible_fields() {
        let q = Map::new();
        let p = parse_payload(
            br#"{"type":501,"devId":"d1","slot":1,"phNum":"138","smsBd":"hi","smsMD5":"AB","msgTs":1700000000000}"#,
            &q,
        );
        assert_eq!(p.parse_status, "ok");
        assert_eq!(get_i64(&p.fields, &["type"]), Some(501));
        assert_eq!(get_event_ts(&p.fields), 1_700_000_000);
        let p = parse_payload(b"type=998&devId=d1", &q);
        assert_eq!(p.parse_status, "form");
        let p = parse_payload(b"not json at all {{{", &q);
        assert_eq!(p.parse_status, "unparsed");
        // 脱敏：token + 641 按键
        let v = redact_push_value(
            &json!({"token":"x","nested":{"password":"y"},"key":"5","dtmf":"9","note":"3"}),
            Some(641),
        );
        let s = v.to_string();
        assert!(
            !s.contains("\"x\"") && !s.contains("\"5\"") && !s.contains("\"9\""),
            "{s}"
        );
    }

    #[test]
    fn redact_identifiers_vcode_embedded_and_body() {
        let v = redact_push_value(
            &json!({
                "type": 501,
                "imsi": "46007337111234",
                "iccId": "898607D3161990212345",
                "msIsdn": "+8613800001234",
                "sim2_imsi": "46001337111235",
                "smsVCode": "654321",
                "smsBd": "您的验证码是654321，请勿泄露",
                "val": "{\"imsi\":\"46007337111234\",\"key\":\"af12secret\"}",
                "note": "sim1_imsi=46007337111234 ok"
            }),
            Some(501),
        );
        let s = v.to_string();
        for plain in [
            "46007337111234",
            "898607D3161990212345",
            "8613800001234",
            "46001337111235",
            "af12secret",
        ] {
            assert!(!s.contains(plain), "{plain} leaked: {s}");
        }
        // smsVCode 字段打码，但正文原样保留（验证码数字在正文内）
        assert_eq!(v["smsVCode"], "***");
        assert_eq!(v["smsBd"], "您的验证码是654321，请勿泄露");
        assert_eq!(v["imsi"], "****1234");
        assert_eq!(v["msIsdn"], "****1234");
    }

    #[test]
    fn dedupe_501_distinguishes_peer_slot_time() {
        let base = |peer: &str, slot: i64, sms_ts: i64| {
            let fields: Map<String, Value> = serde_json::from_value(json!({
                "type": 501, "smsMD5": "ABCDEF0123456789", "smsTs": sms_ts
            }))
            .unwrap();
            dedupe_key(
                &fields,
                Some(501),
                None,
                None,
                "dev1",
                Some(slot),
                peer,
                "hello",
                sms_ts,
                "{}",
                "192.168.1.10",
                "ok",
            )
        };
        let a = base("10086", 1, 1_700_000_000);
        assert_eq!(a, base("10086", 1, 1_700_000_000), "原样重推判重");
        assert_ne!(a, base("95588", 1, 1_700_000_000), "异号码不吞");
        assert_ne!(a, base("10086", 2, 1_700_000_000), "异卡槽不吞");
        assert_ne!(a, base("10086", 1, 1_700_003_600), "不同时间不吞");
    }

    #[test]
    fn parse_get_p_param_and_repeated_keys() {
        // GET+JSON：p=整包 JSON（已 URL 解码后的字段表形态）
        let q = parse_query_fields(Some("p=%7B%22type%22%3A501%2C%22phNum%22%3A%2210086%22%7D"));
        let p = parse_payload(b"", &q);
        assert_eq!(p.parse_status, "query");
        assert_eq!(get_i64(&p.fields, &["type"]), Some(501));
        assert_eq!(get_string(&p.fields, &["phNum"]), "10086");
        assert!(!p.fields.contains_key("p"));
        // GET+FORM 同名参数合并数组（smsBdFrag）
        let q = parse_query_fields(Some("type=501&smsBdFrag=1%2Caa&smsBdFrag=3%2Ccc"));
        let p = parse_payload(b"", &q);
        assert_eq!(
            p.fields["smsBdFrag"],
            json!(["1,aa", "3,cc"]),
            "{:?}",
            p.fields
        );
    }
}
