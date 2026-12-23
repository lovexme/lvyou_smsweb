//! 阶段1 B路：Top5 后端路由 + 设备只读路由。
//!
//! 范围（用户定版）：v1 = 原版对等 + 修假成功/P0 + Top5 新增
//! （telhangup / askwfstore+delwf / restart+slotrst /
//! stat+readcard+ping / HTTP 日志只读三件套）。
//! 明确不做：推送接收、恢复出厂、改 token、写 AES、清空类
//! （clearhttplog 等）、批量关 WiFi/关电、完整扫描/短信/批量配置
//! （后续阶段，架构预留）。
//!
//! 全局约定：
//! - 鉴权/CSRF 由 lib.rs 全局中间件覆盖全部 /api/*（未登录 401、
//!   cookie 写请求需 CSRF），本模块不重复实现。
//! - 单台失败：真实状态码 + {"detail": 中文文案}，绝不 200 假成功。
//! - 批量：HTTP 200 + results 逐台 ok（原版批量语义），但每项如实；
//!   缺失 id 显式 ok:false「设备不存在」（修 F-11 静默消失），
//!   请求 id 去重保序，results 顺序与去重后请求一致。
//! - 全部写操作 + http-log 读取记审计（audit_log，detail 脱敏，
//!   不记密码/token/短信内容）。
//! - 危险操作（restart/slotrst/delwf）必须 confirm:true，
//!   无 confirm 直接 400 且不向设备发请求。
//!
//! 设备侧 cmd 参数（未真机验证，依据 A路 mock/ctrl 契约）：
//! telhangup p1=slot、delwf p1=ssid、slotrst p1=slot、
//! readcard p1=slot、askhttplog p1=ok|err 且 p2=index。
//!
//! v5.2.1 B 路（审查 P1-6）：
//! - restart/slotrst 单台+批量透传设备 type/code 并按四态返回
//!   status：accepted（401+code0，仅受理）/ completed（402+code0）
//!   / failed（code!=0 或明确业务失败）/ unknown（无 type、形态
//!   不明或传输异常）。ok 仅 accepted|completed 为 true，受理
//!   不再报完成；批量逐台同字段，顶层另给 accepted/completed 计数。
//! - WiFi 删除 verified 收紧：askwfstore 形态不明（无法解析为
//!   SSID 列表）或空列表且删前未证实目标存在时标 unconfirmed；
//!   形态正常且目标消失才 verified（删前列表含目标、删后空
//!   列表亦 verified）。

use crate::db::now_ts;
use crate::devices::{
    ctrl_error_detail, ctrl_error_to_api, derived_status, extract_wifi_list, mask_card_value,
    parse_readcard_update, parse_stat_update, redact_sensitive_text, redact_value, DeviceRecord,
    verify_response_identity, verify_physical_target,
};
use crate::error::{ApiError, ApiResult};
use crate::AppState;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

/// 批量重启/卡槽重启单次上限（对齐原版 OTA/配置批量上限 64，
/// contract.md §1.5/1.7；重启是危险操作，不用 WiFi 批量的 128）。
pub const BATCH_RESTART_MAX: usize = 64;
/// 批量并发上限：同时最多 4 台在途，避免整队同时重启冲击供电/AP。
pub const BATCH_CONCURRENCY: usize = 4;
/// 批量错峰：同一批内第 i 台延迟 i*250ms 启动（分批+错峰，
/// 防全 fleet 同一瞬间重启雪崩；差距分析 Top5 #3 约束）。
pub const BATCH_STAGGER_MS: u64 = 250;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/devices", get(list_devices))
        .route("/api/devices/{id}/detail", get(device_detail))
        .route("/api/tel/hangup", post(tel_hangup))
        .route("/api/devices/{id}/wifi/store", get(wifi_store))
        .route("/api/devices/{id}/wifi/delete", post(wifi_delete))
        .route("/api/devices/{id}/restart", post(restart_one))
        .route("/api/devices/batch/restart", post(batch_restart))
        .route(
            "/api/devices/{id}/slot/{slot}/restart",
            post(slot_restart_one),
        )
        .route("/api/devices/batch/slot-restart", post(batch_slot_restart))
        .route("/api/devices/{id}/stat", get(device_stat))
        .route("/api/devices/{id}/card", get(device_card))
        .route("/api/devices/{id}/ping", post(device_ping))
        .route("/api/devices/{id}/http-log/switch", get(http_log_switch))
        .route("/api/devices/{id}/http-log/count", get(http_log_count))
        .route("/api/devices/{id}/http-log/{index}", get(http_log_entry))
}

// ---------- 通用 helper ----------

fn json_ok(body: Value) -> Response {
    (StatusCode::OK, Json(body)).into_response()
}

/// 客户端 IP（审计用）。可选 extractor：真实服务经
/// into_make_service_with_connect_info 提供；oneshot 等无 ConnectInfo
/// 场景回空串，不让 handler 因缺扩展 500（routes::login 的必填
/// ConnectInfo 是阶段0既有先例，此处从宽）。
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

fn client_ip(addr: &ClientIp) -> String {
    addr.0.clone()
}

/// 审计（失败不阻断业务，但不静默吞掉错误细节到响应里；
/// detail 先脱敏，调用方不得传入密码/token/短信内容）。
fn audit(state: &AppState, action: &str, device_id: Option<i64>, ip: &str, detail: &str) {
    let detail = redact_sensitive_text(detail);
    if let Err(e) = state.db.insert_audit(action, device_id, ip, &detail) {
        eprintln!("审计写入失败 action={action} device={device_id:?}: {e}");
    }
}

/// 请求体解析风格对齐 routes.rs：非 JSON/非对象 -> 400 请求体格式错误。
/// 空 body 按 {} 处理（ping/restart 等无必填字段或靠 confirm 校验）。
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

fn parse_slot_value(v: Option<&Value>) -> ApiResult<i64> {
    match v {
        None => Ok(1),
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
    }
}

fn parse_slot_path(raw: &str) -> ApiResult<i64> {
    match raw.trim() {
        "1" => Ok(1),
        "2" => Ok(2),
        _ => Err(ApiError::bad_request("slot must be 1 or 2")),
    }
}

fn require_confirm(body: &Value) -> ApiResult<()> {
    if body.get("confirm") == Some(&Value::Bool(true)) {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "该操作需要确认后才能执行（confirm:true）",
        ))
    }
}

/// v5.2.1（P1-6）：askwfstore 应答形态判定。返回 Some(ssids) 表示
/// 形态正常（可据此判目标存在/消失）；None 表示形态不明，调用方
/// 必须标 unconfirmed，不得按空列表报 verified。
/// 正常形态：SSID 字符串数组 / 对象数组（ssid|name|WIFI_NAME|
/// wifiName 为字符串）/ 含 wifilist|wifiList|list|items|data|val
/// 列表字段的对象 / 单个含 ssid 字段的对象 / 上述形态的 JSON
/// 字符串（mock/文档形态：val 为 JSON 数组字符串）。
/// 形态不明：null/数字/布尔、空字符串、非 JSON 纯文本、空对象、
/// 无列表字段且无 ssid 字段的对象、数组含无 ssid 字段的项。
/// 与 devices::extract_wifi_list 的展示归一不同：此处 fail-closed，
/// 纯文本不按逗号拆分冒充列表。comm_routes WiFi 批量回读共用。
pub(crate) fn wifi_store_ssids(value: &Value) -> Option<Vec<String>> {
    fn inner(value: &Value, depth: usize) -> Option<Vec<String>> {
        if depth > 4 {
            return None;
        }
        match value {
            Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    match item {
                        Value::String(s) if !s.is_empty() => out.push(s.to_string()),
                        Value::Object(map) => {
                            let ssid = ["ssid", "name", "WIFI_NAME", "wifiName"]
                                .iter()
                                .find_map(|k| map.get(*k).and_then(|v| v.as_str()))
                                .filter(|s| !s.is_empty())?;
                            out.push(ssid.to_string());
                        }
                        _ => return None,
                    }
                }
                Some(out)
            }
            Value::Object(map) => {
                for key in ["wifilist", "wifiList", "list", "items", "data", "val"] {
                    if let Some(v) = map.get(key) {
                        return inner(v, depth + 1);
                    }
                }
                let ssid = ["ssid", "name", "WIFI_NAME", "wifiName"]
                    .iter()
                    .find_map(|k| map.get(*k).and_then(|v| v.as_str()))
                    .filter(|s| !s.is_empty())?;
                Some(vec![ssid.to_string()])
            }
            Value::String(s) => {
                let t = s.trim();
                if t.starts_with('[') || t.starts_with('{') {
                    let parsed: Value = serde_json::from_str(t).ok()?;
                    inner(&parsed, depth + 1)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
    inner(value, 0)
}

fn get_device_or_404(state: &AppState, id: i64) -> ApiResult<DeviceRecord> {
    state
        .db
        .get_device(id)
        .map_err(|_| ApiError::internal("服务器内部错误"))?
        .ok_or_else(|| ApiError::not_found("设备不存在"))
}

/// A manual read that omits identity can be cross-checked via ping/stat
/// before displaying or saving its result. Periodic ping never uses this path.
async fn verify_manual_read(
    state: &AppState,
    dev: &DeviceRecord,
    outcome: &crate::ctrl::CtrlOutcome,
) -> ApiResult<bool> {
    if verify_response_identity(state, dev, outcome)? {
        Ok(true)
    } else {
        verify_physical_target(state, dev).await
    }
}
fn validate_expected_query(dev: &DeviceRecord, uri: &Uri) -> ApiResult<()> {
    let params = query_params(uri);
    let mut provided = params.iter().filter(|(key,_)| key == "expected_instance_id");
    if let Some((_, expected)) = provided.next() {
        if expected.trim().is_empty() || provided.next().is_some() {
            return Err(ApiError::bad_request("expected_instance_id 不合法"));
        }
        if expected != &dev.instance_id {
            return Err(ApiError::new(StatusCode::CONFLICT, TARGET_CHANGED));
        }
    }
    Ok(())
}

fn query_params(uri: &Uri) -> Vec<(String, String)> {
    let Some(q) = uri.query() else {
        return Vec::new();
    };
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (pct_decode(k), pct_decode(v))
        })
        .collect()
}

fn query_get<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn pct_decode(s: &str) -> String {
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

fn parse_query_i64(params: &[(String, String)], key: &str, default: i64) -> ApiResult<i64> {
    match query_get(params, key) {
        None => Ok(default),
        Some(v) => v
            .trim()
            .parse::<i64>()
            .map_err(|_| ApiError::bad_request(format!("参数 {key} 不合法"))),
    }
}

// ---------- 设备列表 / 详情 ----------

/// GET /api/devices?page&page_size&q&group
/// 分页信封 + online/offline 计数（派生口径，过滤后分页前）；
/// items 不含 passwd/token。纯 DB 读，不探测设备（原版一致）。
async fn list_devices(State(state): State<Arc<AppState>>, uri: Uri) -> ApiResult<Response> {
    let params = query_params(&uri);
    let page = parse_query_i64(&params, "page", 1)?;
    let page_size = parse_query_i64(&params, "page_size", 500)?;
    if page < 1 {
        return Err(ApiError::bad_request("page 必须 >= 1"));
    }
    if !(1..=1000).contains(&page_size) {
        return Err(ApiError::bad_request("page_size 必须在 1-1000 之间"));
    }
    let q = query_get(&params, "q").unwrap_or("");
    let group = query_get(&params, "group").unwrap_or("");
    if q.chars().count() > 128 {
        return Err(ApiError::bad_request("q 过长"));
    }
    if group.chars().count() > 64 {
        return Err(ApiError::bad_request("group 过长"));
    }
    let now = now_ts();
    let (items, total, online, offline) = state
        .db
        .list_devices_with_window(
            page,
            page_size,
            q,
            group,
            now,
            state.config.heartbeat_window_secs,
        )
        .map_err(|_| ApiError::internal("服务器内部错误"))?;
    let pages = if total == 0 {
        0
    } else {
        (total + page_size - 1) / page_size
    };
    Ok(json_ok(json!({
        "items": items.iter().map(|d| d.to_api_json_with_window(now, state.config.heartbeat_window_secs)).collect::<Vec<_>>(),
        "total": total,
        "page": page,
        "page_size": page_size,
        "pages": pages,
        "online_count": online,
        "offline_count": offline,
    })))
}

fn saved_for_device(result: Result<bool, String>) -> ApiResult<()> {
    match result {
        Ok(true) => Ok(()),
        Ok(false) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "设备已变化，请刷新后重试",
        )),
        Err(_) => Err(ApiError::internal("设备状态保存失败")),
    }
}

/// 详情实时 stat 补取的超时上限：与 askwfstore 并发执行，
/// 任一失败/超时只降级为 DB 值 + error 字段，不拖垮详情。
pub const DETAIL_STAT_TIMEOUT_MS: u64 = 3000;

/// GET /api/devices/{id}/detail
/// 设备 + wifilist（真调 askwfstore；失败 wifilist=[] 并带 wifi_error，
/// 不再静默 stub，修 F-18）+ v5.1.1 详情字段（复核 06）：
/// device 内含 instance_id、current_wifi（当前 SSID，stat 解码）、
/// signal、wifi_signal、model/firmware（hwVer 拆分）、plmn/operator
/// （分开，无映射 operator 可空）、sims.simX 的
/// plmn/status/sim_status/available。打开详情时并发实时补取 stat
/// 并回写 DB 后重读（stat_source="live"）；stat 失败/超时则用 DB
/// 存量值（stat_source="db"）并带 stat_error 区分，不冒充实时。
/// forwardconfig 保持 {} 并注明后续阶段（结构化转发配置属 v1.1）。
async fn device_detail(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    uri: Uri,
) -> ApiResult<Response> {
    let id = parse_id(&id)?;
    let _guard = crate::db::device_write_lock(id).lock_owned().await;
    let dev = state
        .db
        .get_device(id)
        .map_err(|_| ApiError::internal("服务器内部错误"))?
        // 原版详情 404 文案（contract.md §1.3 #10），保持对等
        .ok_or_else(|| ApiError::not_found("Device not found"))?;
    validate_expected_query(&dev, &uri)?;
    let target = dev.to_target();
    let stat_timeout = Duration::from_millis(DETAIL_STAT_TIMEOUT_MS).min(state.ctrl.timeout);
    let (stat_res, wifi_res) = tokio::join!(
        tokio::time::timeout(stat_timeout, state.ctrl.call(&target, "stat", &[])),
        state.ctrl.call(&target, "askwfstore", &[]),
    );
    let mut identity_verified = false;
    if let Ok(Ok(ref outcome)) = stat_res {
        identity_verified = verify_response_identity(&state, &dev, outcome)?;
    }
    let current = get_device_or_404(&state, id)?;
    let (wifilist, wifi_error) = match wifi_res {
        Ok(outcome) => {
            identity_verified |= verify_response_identity(&state, &current, &outcome)?;
            (extract_wifi_list(&outcome.value), None)
        },
        Err(e) => (json!([]), Some(ctrl_error_detail(&e))),
    };
    if !identity_verified && (wifi_error.is_none() || matches!(stat_res, Ok(Ok(_)))) {
        identity_verified = verify_physical_target(&state, &current).await?;
    }
    let mut dev = dev;
    if wifi_error.is_none() && !matches!(stat_res, Ok(Ok(_))) {
        dev.last_seen = now_ts();
        saved_for_device(state.db.touch_instance(&dev, dev.last_seen, "probe"))?;
        dev.last_seen_source = "probe".into();
    }
    let (dev, stat_source, stat_error) = match stat_res {
        Ok(Ok(outcome)) => {
            let now = now_ts();
            saved_for_device(state.db.touch_instance(&dev, now, "probe"))?;
            let upd = parse_stat_update(&outcome.value);
            if upd != Default::default() {
                saved_for_device(state.db.update_instance_stat(&dev, &upd))?;
            }
            // 回写后重读，详情展示与落库一致（stat 回写后能读到）
            let fresh = get_device_or_404(&state, id)?;
            (fresh, "live", None)
        }
        Ok(Err(e)) => (dev, "db", Some(ctrl_error_detail(&e))),
        Err(_) => (
            dev,
            "db",
            Some(format!(
                "stat 实时补取超时（>{}ms），展示数据库存量值",
                stat_timeout.as_millis()
            )),
        ),
    };
    let now = now_ts();
    let mut device = dev.to_api_json_with_window(now, state.config.heartbeat_window_secs);
    if let Some(obj) = device.as_object_mut() {
        // 原版详情在 device 内附带 sim 平铺字段
        obj.insert("sim1number".into(), json!(dev.sim1number));
        obj.insert("sim1operator".into(), json!(dev.sim1operator));
        obj.insert("sim1signal".into(), json!(dev.sim1signal));
        obj.insert("sim1plmn".into(), json!(dev.sim1_plmn));
        obj.insert("sim1_status".into(), json!(dev.sim1_status));
        obj.insert("sim2number".into(), json!(dev.sim2number));
        obj.insert("sim2operator".into(), json!(dev.sim2operator));
        obj.insert("sim2signal".into(), json!(dev.sim2signal));
        obj.insert("sim2plmn".into(), json!(dev.sim2_plmn));
        obj.insert("sim2_status".into(), json!(dev.sim2_status));
    }
    let mut body = json!({
        "device": device,
        "forwardconfig": {},
        "forwardconfig_note": "转发配置结构化读取为后续阶段（v1.1），当前不返回冒充数据",
        "wifilist": wifilist,
        "stat_source": stat_source,
        "identity_verified": identity_verified,
    });
    if let Some(err) = wifi_error {
        body["wifi_error"] = json!(err);
    }
    if let Some(err) = stat_error {
        body["stat_error"] = json!(err);
    }
    Ok(json_ok(body))
}

// ---------- Top5 #1 telhangup ----------

/// POST /api/tel/hangup {deviceId, slot?}
/// 设备侧 telhangup 需 p1=slot；API 兼容 {deviceId}（slot 缺省 1，
/// 拨号页应传实际 slot）。写操作记审计；失败真实状态码。
async fn tel_hangup(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = client_ip(&addr);
    let body = parse_body(&body)?;
    let device_id = match body.get("deviceId").or_else(|| body.get("device_id")) {
        Some(Value::Number(n)) => n
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or_else(|| ApiError::bad_request("请求体格式错误"))?,
        Some(_) => return Err(ApiError::bad_request("请求体格式错误")),
        None => return Err(ApiError::bad_request("deviceId required")),
    };
    let slot = parse_slot_value(body.get("slot"))?;
    let dev = get_device_or_404(&state, device_id)?;
    let _guard = tokio::time::timeout(
        Duration::from_secs(5),
        crate::db::device_write_lock(device_id).lock_owned(),
    )
    .await
    .map_err(|_| ApiError::new(StatusCode::CONFLICT, "设备正忙，操作未下发，请重新确认"))?;
    if !crate::comm_routes::same_target(&state, &dev) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "设备已变化，操作未下发，请重新确认",
        ));
    }
    crate::comm_routes::verify_instance(&dev, &body)?;
    // Hangup is a stop action, so do not require the online/available flag;
    // however a supplied SIM number must still be the current slot number.
    if let Some(expected) = body.get("expected_number") {
        let current = get_device_or_404(&state, device_id)?;
        let number = if slot == 1 { &current.sim1number } else { &current.sim2number };
        if number.trim().is_empty() || expected.as_str().map(str::trim) != Some(number.trim()) {
            return Err(ApiError::new(StatusCode::CONFLICT, "所选卡槽号码已变化，请重新选择"));
        }
    }
    verify_physical_target(&state, &dev).await?;
    let slot_s = slot.to_string();
    // v5.1.1（03）：受理≠完成，透传设备 type 并按 status 语义返回。
    match state
        .ctrl
        .call_typed(&dev.to_target(), "telhangup", &[&slot_s])
        .await
    {
        Ok(outcome) => {
            if verify_response_identity(&state, &dev, &outcome).is_err() {
                return Ok((StatusCode::BAD_GATEWAY, Json(json!({"ok":false,"status":"unknown","detail":"返回设备身份不一致，操作结果未确认","deviceId":device_id,"slot":slot}))).into_response());
            }
            let _ = state.db.touch_instance(&dev, now_ts(), "probe");
            let status = outcome.call_status();
            audit(
                &state,
                "tel_hangup",
                Some(device_id),
                &ip,
                &format!(
                    "slot={slot} status={} type={:?} code={}",
                    status.as_str(),
                    outcome.device_type,
                    outcome.code
                ),
            );
            let message = match status {
                crate::ctrl::CallStatus::Accepted => "挂机已受理，等待确认",
                crate::ctrl::CallStatus::Completed => "挂机执行完成",
                crate::ctrl::CallStatus::Failed => "挂机明确失败",
                crate::ctrl::CallStatus::Unknown => "挂机结果未知",
            };
            Ok(json_ok(json!({
                "ok": matches!(
                    status,
                    crate::ctrl::CallStatus::Accepted | crate::ctrl::CallStatus::Completed
                ),
                "status": status.as_str(),
                "deviceId": device_id,
                "device_id": device_id,
                "slot": slot,
                "device_type": outcome.device_type,
                "device_code": outcome.code,
                "code": outcome.code,
                "note": outcome.note,
                "message": message,
                "value": redact_value(&outcome.value),
            })))
        }
        Err(f) => {
            let status = f.call_status();
            audit(
                &state,
                "tel_hangup",
                Some(device_id),
                &ip,
                &format!(
                    "slot={slot} status={} type={:?} code={:?} failed: {}",
                    status.as_str(),
                    f.device_type,
                    f.code,
                    ctrl_error_detail(&f.error)
                ),
            );
            let api_err = ctrl_error_to_api(f.error.clone());
            Ok((
                api_err.status,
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
                    "message": if status == crate::ctrl::CallStatus::Failed {
                        "挂机明确失败"
                    } else {
                        "挂机结果未知"
                    },
                    "detail": api_err.detail,
                })),
            )
                .into_response())
        }
    }
}

// ---------- Top5 #2 WiFi 回读/删除 ----------

/// GET /api/devices/{id}/wifi/store -> askwfstore（密码字段脱敏）
async fn wifi_store(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    uri: Uri,
) -> ApiResult<Response> {
    let id = parse_id(&id)?;
    let _guard = crate::db::device_write_lock(id).lock_owned().await;
    let dev = get_device_or_404(&state, id)?;
    validate_expected_query(&dev, &uri)?;
    let outcome = state
        .ctrl
        .call(&dev.to_target(), "askwfstore", &[])
        .await
        .map_err(ctrl_error_to_api)?;
    let identity_verified = verify_manual_read(&state, &dev, &outcome).await?;
    saved_for_device(state.db.touch_instance(&dev, now_ts(), "probe"))?;
    Ok(json_ok(json!({
        "ok": true,
        "deviceId": id,
        "instance_id": dev.instance_id,
        "identity_verified": identity_verified,
        "code": outcome.code,
        "wifilist": extract_wifi_list(&outcome.value),
    })))
}

/// POST /api/devices/{id}/wifi/delete {ssid, confirm:true, expected_instance_id} -> delwf
/// 无 confirm 400 且不发请求。删当前热点可能失联，前端须强提示。
async fn wifi_delete(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = client_ip(&addr);
    let id = parse_id(&id)?;
    let body = parse_body(&body)?;
    if let Err(e) = require_confirm(&body) {
        audit(
            &state,
            "wifi_delete",
            Some(id),
            &ip,
            "rejected: confirm missing",
        );
        return Err(e);
    }
    let ssid = match body.get("ssid") {
        Some(Value::String(s)) if !s.is_empty() && s.chars().count() <= 128 => {
            s.to_string()
        }
        Some(Value::String(_)) => return Err(ApiError::bad_request("ssid 不能为空且不得过长")),
        Some(_) => return Err(ApiError::bad_request("请求体格式错误")),
        None => return Err(ApiError::bad_request("ssid required")),
    };
    let expected = required_instance(&body)?;
    let dev = get_device_or_404(&state, id)?;
    if dev.instance_id != expected {
        return Err(ApiError::new(StatusCode::CONFLICT, TARGET_CHANGED));
    }
    let _guard = tokio::time::timeout(
        Duration::from_secs(5),
        crate::db::device_write_lock(id).lock_owned(),
    )
    .await
    .map_err(|_| ApiError::new(StatusCode::CONFLICT, "设备正忙，操作未下发，请重新确认"))?;
    if !crate::comm_routes::same_target(&state, &dev) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "设备已变化，操作未下发，请重新确认",
        ));
    }
    // Require an exact target to still exist in the stored-network list.
    // Some firmware may fold SSID case when deleting: if a distinct name
    // differs only in case, refusing is safer than risking both networks.
    let before = match state.ctrl.call(&dev.to_target(), "askwfstore", &[]).await {
        Ok(pre) => {
            if !verify_response_identity(&state, &dev, &pre)? {
                verify_physical_target(&state, &dev).await?;
            }
            wifi_store_ssids(&pre.value)
        },
        Err(_) => None,
    };
    // The baseline query awaits the device. Recheck the endpoint after that wait.
    if !crate::comm_routes::same_target(&state, &dev) {
        return Err(ApiError::new(StatusCode::CONFLICT, TARGET_CHANGED));
    }
    let reason = match &before {
        Some(ssids) if !ssids.iter().any(|x| x == &ssid) =>
            Some("删前未证实目标 SSID 存在，请刷新列表，操作未下发"),
        Some(ssids) if ssids.iter().any(|x| x != &ssid && x.eq_ignore_ascii_case(&ssid)) =>
            Some("存在仅大小写不同的 SSID，设备删除匹配规则未确认，操作未下发"),
        Some(_) => None,
        None => Some("无法读取删除前的 WiFi 列表，操作未下发"),
    };
    if let Some(reason) = reason {
        audit(&state, "wifi_delete", Some(id), &ip, reason);
        return Ok((StatusCode::BAD_GATEWAY, Json(json!({
            "ok":false,"status":"unconfirmed","unconfirmed":true,"verified":false,
            "not_dispatched":true,"device_id":id,"deviceId":id,"ssid":ssid,
            "error":reason,"detail":reason,
        }))).into_response());
    }
    let pre_present = true;
    match state
        .ctrl
        .call_typed(&dev.to_target(), "delwf", &[&ssid])
        .await
    {
        Ok(outcome) => {
            if verify_response_identity(&state, &dev, &outcome).is_err() {
                return Ok((StatusCode::BAD_GATEWAY, Json(json!({"ok":false,"status":"unconfirmed","unconfirmed":true,"verified":false,"detail":"返回设备身份不一致，操作结果未确认","deviceId":id,"ssid":ssid}))).into_response());
            }
            let _ = state.db.touch_instance(&dev, now_ts(), "probe");
            // 删除后回读核对：形态正常且目标消失才 verified；
            // 仍存在/回读失败/形态不明一律 unconfirmed。
            let readback = state.ctrl.call(&dev.to_target(), "askwfstore", &[]).await;
            let (ok, status, verified, error) = match &readback {
                Ok(rb) if verify_response_identity(&state, &dev, rb).is_ok() => match wifi_store_ssids(&rb.value) {
                    Some(ssids) if ssids.iter().any(|x| x == &ssid) => (
                        false,
                        "unconfirmed",
                        false,
                        Some("删除后回读仍存在该 SSID，结果未确认"),
                    ),
                    Some(_) => (true, "ok", true, None),
                    None => (
                        false,
                        "unconfirmed",
                        false,
                        Some("删除后回读 askwfstore 形态不明，结果未确认"),
                    ),
                },
                _ => (
                    false,
                    "unconfirmed",
                    false,
                    Some("删除后回读失败，结果未确认"),
                ),
            };
            audit(
                &state,
                "wifi_delete",
                Some(id),
                &ip,
                &format!(
                    "ssid={ssid} status={status} verified={verified} pre_present={pre_present} type={:?} code={}",
                    outcome.device_type, outcome.code
                ),
            );
            // 回读未确认不得返回 200 假成功（contract F-01）：未确认返回 502。
            let http_status = if ok {
                StatusCode::OK
            } else {
                StatusCode::BAD_GATEWAY
            };
            Ok((
                http_status,
                Json(json!({
                    "ok": ok,
                    "status": status,
                    "unconfirmed": !ok,
                    "verified": verified,
                    "deviceId": id,
                    "device_id": id,
                    "ssid": ssid,
                    "code": outcome.code,
                    "device_code": outcome.code,
                    "device_type": outcome.device_type,
                    "note": outcome.note,
                    "error": error,
                    "detail": error,
                    "value": redact_value(&outcome.value),
                })),
            )
                .into_response())
        }
        Err(f) => {
            let status = f.call_status();
            let detail = ctrl_error_detail(&f.error);
            audit(
                &state,
                "wifi_delete",
                Some(id),
                &ip,
                &format!(
                    "ssid={ssid} status={} type={:?} code={:?} failed: {detail}",
                    status.as_str(),
                    f.device_type,
                    f.code
                ),
            );
            let api_err = ctrl_error_to_api(f.error);
            Ok((
                api_err.status,
                Json(json!({
                    "ok": false,
                    "status": status.as_str(),
                    "unconfirmed": status == crate::ctrl::CallStatus::Unknown,
                    "verified": false,
                    "deviceId": id,
                    "device_id": id,
                    "ssid": ssid,
                    "code": f.code,
                    "device_code": f.code,
                    "device_type": f.device_type,
                    "note": f.note,
                    "error": detail,
                    "detail": detail,
                })),
            )
                .into_response())
        }
    }
}

// ---------- Top5 #3 restart / slotrst（单台 + 批量） ----------

/// v5.2.1（P1-6）：restart/slotrst 四态结果。status 契约与拨号/
/// 挂机一致：accepted=401+code0 仅受理 / completed=402+code0 /
/// failed=code!=0 明确失败 / unknown=无 type、形态不明或传输
/// 异常。ok 仅 accepted|completed；前端必须按 status 展示，
/// accepted 不得文案为「已重启」。
struct RestartResult {
    status: crate::ctrl::CallStatus,
    device_type: Option<i64>,
    code: Option<i64>,
    note: String,
    error: Option<String>,
    http_status: StatusCode,
}

impl RestartResult {
    fn ok(&self) -> bool {
        matches!(
            self.status,
            crate::ctrl::CallStatus::Accepted | crate::ctrl::CallStatus::Completed
        )
    }
    fn message(&self, label: &str) -> String {
        if let Some(e) = &self.error {
            return e.clone();
        }
        match self.status {
            crate::ctrl::CallStatus::Accepted => {
                format!("{label}已受理，等待执行确认（不代表已完成）")
            }
            crate::ctrl::CallStatus::Completed => format!("{label}执行完成"),
            crate::ctrl::CallStatus::Failed => format!("{label}明确失败"),
            crate::ctrl::CallStatus::Unknown => {
                format!("设备应答形态不明，{label}结果未确认")
            }
        }
    }
}

async fn restart_device(
    state: &AppState,
    dev: &DeviceRecord,
    cmd: &str,
    params: &[&str],
) -> RestartResult {
    let _guard = crate::db::device_write_lock(dev.id).lock_owned().await;
    if !crate::comm_routes::same_target(state, dev) {
        return RestartResult {
            status: crate::ctrl::CallStatus::Failed,
            device_type: None,
            code: None,
            note: String::new(),
            error: Some("设备已变化，请刷新并重新确认".into()),
            http_status: StatusCode::CONFLICT,
        };
    }
    if let Err(e) = verify_physical_target(state, dev).await {
        return RestartResult { status: crate::ctrl::CallStatus::Failed, device_type: None, code: None, note: String::new(), error: Some(e.detail), http_status: e.status };
    }
    // confirm 门已在 handler 校验；此处用 call_typed 透传 type，
    // 不再受理（401）即 ok 冒充完成。
    match state.ctrl.call_typed(&dev.to_target(), cmd, params).await {
        Ok(outcome) => {
            if verify_response_identity(state, dev, &outcome).is_err() {
                return RestartResult { status: crate::ctrl::CallStatus::Unknown, device_type: None, code: None, note: String::new(), error: Some("返回设备身份不一致，操作结果未确认".into()), http_status: StatusCode::BAD_GATEWAY };
            }
            let _ = state.db.touch_instance(dev, now_ts(), "probe");
            RestartResult {
                status: outcome.call_status(),
                device_type: outcome.device_type,
                code: Some(outcome.code),
                note: outcome.note,
                error: None,
                http_status: StatusCode::OK,
            }
        }
        Err(f) => {
            let detail = ctrl_error_detail(&f.error);
            let status = f.call_status();
            let api_err = ctrl_error_to_api(f.error);
            RestartResult {
                status,
                device_type: f.device_type,
                code: f.code,
                note: f.note,
                error: Some(detail),
                http_status: api_err.status,
            }
        }
    }
}

fn restart_response(id: i64, slot: Option<i64>, label: &str, r: &RestartResult) -> Response {
    let mut body = json!({
        "ok": r.ok(),
        "status": r.status.as_str(),
        "deviceId": id,
        "device_id": id,
        "code": r.code,
        "device_code": r.code,
        "device_type": r.device_type,
        "note": r.note,
        "message": r.message(label),
    });
    if let Some(slot) = slot {
        body["slot"] = json!(slot);
    }
    if let Some(e) = &r.error {
        body["error"] = json!(e);
        body["detail"] = json!(e);
    }
    (r.http_status, Json(body)).into_response()
}

const TARGET_CHANGED: &str = "设备身份已变化，请刷新并重新确认";

fn required_instance(body: &Value) -> ApiResult<&str> {
    body.get("expected_instance_id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("expected_instance_id required"))
}

fn restart_expected_instances<'a>(
    body: &'a Value,
    ids: &[i64],
) -> ApiResult<&'a serde_json::Map<String, Value>> {
    let expected = body
        .get("expected_instances")
        .and_then(Value::as_object)
        .ok_or_else(|| ApiError::bad_request("expected_instances required"))?;
    if expected.len() != ids.len()
        || ids.iter().any(|id| {
            expected
                .get(&id.to_string())
                .and_then(Value::as_str)
                .is_none_or(|value| value.trim().is_empty())
        })
    {
        return Err(ApiError::bad_request(
            "expected_instances must cover exactly device_ids",
        ));
    }
    Ok(expected)
}

fn restart_explicit_slot(body: &Value) -> ApiResult<i64> {
    parse_slot_value(Some(
        body.get("slot")
            .ok_or_else(|| ApiError::bad_request("slot required"))?,
    ))
}

/// POST /api/devices/{id}/restart {confirm:true, expected_instance_id}
/// 响应 status 四态见 RestartResult；受理（accepted）HTTP 200
/// 但 ok 语义仅「未明确失败」，完成须看 status=completed。
async fn restart_one(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = client_ip(&addr);
    let id = parse_id(&id)?;
    let body = parse_body(&body)?;
    if let Err(e) = require_confirm(&body) {
        audit(
            &state,
            "restart",
            Some(id),
            &ip,
            "rejected: confirm missing",
        );
        return Err(e);
    }
    let expected = required_instance(&body)?;
    let dev = get_device_or_404(&state, id)?;
    if dev.instance_id != expected {
        return Err(ApiError::new(StatusCode::CONFLICT, TARGET_CHANGED));
    }
    let r = restart_device(&state, &dev, "restart", &[]).await;
    audit(
        &state,
        "restart",
        Some(id),
        &ip,
        &format!(
            "status={} type={:?} code={:?}{}",
            r.status.as_str(),
            r.device_type,
            r.code,
            r.error
                .as_ref()
                .map(|e| format!(" failed: {e}"))
                .unwrap_or_default()
        ),
    );
    Ok(restart_response(id, None, "重启", &r))
}

/// POST /api/devices/{id}/slot/{slot}/restart {confirm:true}，slot∈{1,2}
async fn slot_restart_one(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    Path((id, slot)): Path<(String, String)>,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = client_ip(&addr);
    let id = parse_id(&id)?;
    let slot = parse_slot_path(&slot)?;
    let body = parse_body(&body)?;
    if let Err(e) = require_confirm(&body) {
        audit(
            &state,
            "slot_restart",
            Some(id),
            &ip,
            "rejected: confirm missing",
        );
        return Err(e);
    }
    let expected = required_instance(&body)?;
    let dev = get_device_or_404(&state, id)?;
    if dev.instance_id != expected {
        return Err(ApiError::new(StatusCode::CONFLICT, TARGET_CHANGED));
    }
    if restart_explicit_slot(&body)? != slot {
        return Err(ApiError::bad_request(
            "slot does not match confirmed path slot",
        ));
    }
    let slot_s = slot.to_string();
    let r = restart_device(&state, &dev, "slotrst", &[&slot_s]).await;
    audit(
        &state,
        "slot_restart",
        Some(id),
        &ip,
        &format!(
            "slot={slot} status={} type={:?} code={:?}{}",
            r.status.as_str(),
            r.device_type,
            r.code,
            r.error
                .as_ref()
                .map(|e| format!(" failed: {e}"))
                .unwrap_or_default()
        ),
    );
    Ok(restart_response(id, Some(slot), "卡槽重启", &r))
}

/// 批量请求解析：device_ids 去重保序 + confirm + 上限。
/// 无 confirm 整批 400（不发任何设备请求）。
fn parse_batch_ids(body: &Value) -> ApiResult<Vec<i64>> {
    require_confirm(body)?;
    let ids = match body.get("device_ids") {
        Some(Value::Array(items)) => {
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
            out
        }
        Some(_) => return Err(ApiError::bad_request("请求体格式错误")),
        None => return Err(ApiError::bad_request("device_ids required")),
    };
    if ids.is_empty() {
        return Err(ApiError::bad_request("device_ids required"));
    }
    if ids.len() > BATCH_RESTART_MAX {
        return Err(ApiError::bad_request(format!(
            "单次批量重启不得超过 {BATCH_RESTART_MAX} 台"
        )));
    }
    Ok(ids)
}

/// 批量执行：分批（每批 BATCH_CONCURRENCY 台）+ 批内错峰启动，
/// results 保序；缺失 id 显式失败不发请求。
async fn run_batch(
    state: Arc<AppState>,
    ids: Vec<i64>,
    expected_instances: &serde_json::Map<String, Value>,
    cmd: &'static str,
    params: Vec<String>,
    action: &'static str,
    client_ip: String,
) -> Response {
    // 先解析设备行，缺失 id 占位
    enum Slot {
        Missing(i64),
        Changed(i64),
        Device(DeviceRecord),
    }
    let mut slots: Vec<Slot> = Vec::with_capacity(ids.len());
    for id in &ids {
        match state.db.get_device(*id) {
            Ok(Some(dev))
                if expected_instances
                    .get(&id.to_string())
                    .and_then(Value::as_str)
                    == Some(dev.instance_id.as_str()) =>
            {
                slots.push(Slot::Device(dev))
            }
            Ok(Some(_)) => slots.push(Slot::Changed(*id)),
            _ => slots.push(Slot::Missing(*id)),
        }
    }
    let mut results: Vec<Value> = slots
        .iter()
        .map(|s| match s {
            Slot::Missing(id) => json!({
                "id": id, "ip": "", "ok": false, "status": "failed",
                "device_type": null, "code": null, "error": "设备不存在"
            }),
            Slot::Changed(id) => json!({
                "id": id, "ip": "", "ok": false, "status": "failed",
                "device_type": null, "code": null, "error": TARGET_CHANGED
            }),
            Slot::Device(dev) => json!({
                "id": dev.id, "ip": dev.ip, "ok": false, "status": "unknown"
            }),
        })
        .collect();

    let device_indexes: Vec<usize> = slots
        .iter()
        .enumerate()
        .filter_map(|(i, s)| match s {
            Slot::Device(_) => Some(i),
            Slot::Missing(_) | Slot::Changed(_) => None,
        })
        .collect();

    for chunk in device_indexes.chunks(BATCH_CONCURRENCY) {
        let mut handles = Vec::with_capacity(chunk.len());
        for (pos, &idx) in chunk.iter().enumerate() {
            let Slot::Device(dev) = &slots[idx] else {
                unreachable!()
            };
            let dev = dev.clone();
            let state = state.clone();
            let params = params.clone();
            handles.push(tokio::spawn(async move {
                // 错峰：批内第 pos 台延迟 pos*BATCH_STAGGER_MS 启动
                if pos > 0 {
                    tokio::time::sleep(Duration::from_millis(BATCH_STAGGER_MS * pos as u64)).await;
                }
                let pref: Vec<&str> = params.iter().map(|s| s.as_str()).collect();
                let r = restart_device(&state, &dev, cmd, &pref).await;
                (idx, dev.id, dev.ip.clone(), r)
            }));
        }
        for handle in handles {
            match handle.await {
                Ok((idx, id, ip, r)) => {
                    // v5.2.1（P1-6）：逐台透传四态，受理不报完成
                    let label = if cmd == "slotrst" {
                        "卡槽重启"
                    } else {
                        "重启"
                    };
                    let mut item = json!({
                        "id": id, "ip": ip, "ok": r.ok(),
                        "status": r.status.as_str(),
                        "device_type": r.device_type,
                        "code": r.code, "device_code": r.code,
                        "note": r.note, "message": r.message(label),
                    });
                    if let Some(e) = &r.error {
                        item["error"] = json!(e);
                    }
                    results[idx] = item;
                    audit(
                        &state,
                        action,
                        Some(id),
                        &client_ip,
                        &format!(
                            "status={} type={:?} code={:?}{}",
                            r.status.as_str(),
                            r.device_type,
                            r.code,
                            r.error
                                .as_ref()
                                .map(|e| format!(" failed: {e}"))
                                .unwrap_or_default()
                        ),
                    );
                }
                Err(join_err) => {
                    // 任务异常不冒充成功：对应位置保持 ok:false 并补 error
                    eprintln!("批量任务异常: {join_err}");
                }
            }
        }
    }
    // 缺失 id 也记审计（尝试记录）
    for slot in &slots {
        match slot {
            Slot::Missing(id) => audit(&state, action, Some(*id), &client_ip, "failed: 设备不存在"),
            Slot::Changed(id) => audit(&state, action, Some(*id), &client_ip, TARGET_CHANGED),
            Slot::Device(_) => {}
        }
    }
    // 任务异常兜底：仍为占位 ok:false 且无 error 的补明原因
    for r in results.iter_mut() {
        if r["ok"] == json!(false) && r.get("error").is_none() {
            r["error"] = json!("批量任务异常，结果未确认");
        }
    }
    let success = results.iter().filter(|r| r["ok"] == json!(true)).count();
    let accepted = results
        .iter()
        .filter(|r| r["status"] == json!("accepted"))
        .count();
    let completed = results
        .iter()
        .filter(|r| r["status"] == json!("completed"))
        .count();
    let total = results.len();
    json_ok(json!({
        "ok": success == total,
        "results": results,
        "success_count": success,
        "failure_count": total - success,
        "accepted_count": accepted,
        "completed_count": completed,
    }))
}

/// POST /api/devices/batch/restart {device_ids, confirm:true}
async fn batch_restart(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = client_ip(&addr);
    let body = parse_body(&body)?;
    let ids = match parse_batch_ids(&body) {
        Ok(ids) => ids,
        Err(e) => {
            audit(
                &state,
                "batch_restart",
                None,
                &ip,
                &format!("rejected: {}", e.detail),
            );
            return Err(e);
        }
    };
    let expected = restart_expected_instances(&body, &ids)?;
    Ok(run_batch(
        state,
        ids,
        expected,
        "restart",
        Vec::new(),
        "batch_restart",
        ip,
    )
    .await)
}

/// POST /api/devices/batch/slot-restart {device_ids, slot, confirm:true}
async fn batch_slot_restart(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = client_ip(&addr);
    let body = parse_body(&body)?;
    let slot = restart_explicit_slot(&body)?;
    let ids = match parse_batch_ids(&body) {
        Ok(ids) => ids,
        Err(e) => {
            audit(
                &state,
                "batch_slot_restart",
                None,
                &ip,
                &format!("rejected: {}", e.detail),
            );
            return Err(e);
        }
    };
    let expected = restart_expected_instances(&body, &ids)?;
    Ok(run_batch(
        state,
        ids,
        expected,
        "slotrst",
        vec![slot.to_string()],
        "batch_slot_restart",
        ip,
    )
    .await)
}

// ---------- Top5 #4 stat / readcard / ping ----------

/// GET /api/devices/{id}/stat -> stat
/// 成功 touch lastSeen 并尽量回写 sim/firmware 字段（防御性解析，
/// 缺失不报错不清空）。响应中 ICCID/IMSI 脱敏。
///
/// 设计约束（差距分析 Top5 #4）：**禁止批量轮询 stat**——stat 是
/// 单台排障入口，不提供 batch stat 路由，前端不得对设备列表逐台
/// 定时轮询（会打爆设备 HTTP 与 token 通道）；在线判定走 lastSeen
/// 派生 + 单台 ping。响应 design_note 同步注明。
async fn device_stat(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    uri: Uri,
) -> ApiResult<Response> {
    let id = parse_id(&id)?;
    let _guard = crate::db::device_write_lock(id).lock_owned().await;
    let dev = get_device_or_404(&state, id)?;
    validate_expected_query(&dev, &uri)?;
    let outcome = state
        .ctrl
        .call(&dev.to_target(), "stat", &[])
        .await
        .map_err(ctrl_error_to_api)?;
    let identity_verified = verify_response_identity(&state, &dev, &outcome)?;
    let now = now_ts();
    saved_for_device(state.db.touch_instance(&dev, now, "probe"))?;
    let upd = parse_stat_update(&outcome.value);
    if upd != Default::default() {
        saved_for_device(state.db.update_instance_stat(&dev, &upd))?;
    }
    Ok(json_ok(json!({
        "ok": true,
        "deviceId": id,
        "instance_id": dev.instance_id,
        "identity_verified": identity_verified,
        "code": outcome.code,
        "status": derived_status(now, now),
        "lastSeen": now,
        // v5.1.1 解析摘要（与落库/详情字段同源）：无卡状态、PLMN、
        // 型号/固件拆分、当前 WiFi 一目了然，不必前端再解析 stat 原文
        "parsed": {
            "current_wifi": upd.current_wifi.clone().unwrap_or_default(),
            "wifi_signal": upd.wifi_signal.unwrap_or(0),
            "model": upd.model.clone().unwrap_or_default(),
            "firmware": upd.firmware_version.clone().unwrap_or_default(),
            "sim1_status": upd.sim1_status.clone().unwrap_or_default(),
            "sim1_plmn": upd.sim1_plmn.clone().unwrap_or_default(),
            "sim2_status": upd.sim2_status.clone().unwrap_or_default(),
            "sim2_plmn": upd.sim2_plmn.clone().unwrap_or_default(),
        },
        "stat": mask_card_value(&outcome.value),
        "design_note": "stat 为单台排障入口，禁止批量/定时轮询；在线判定走 lastSeen 派生与单台 ping",
    })))
}

/// GET /api/devices/{id}/card?slot= -> readcard
/// ICCID/IMSI 脱敏展示（保留尾4）；成功 touch lastSeen。
async fn device_card(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    uri: Uri,
) -> ApiResult<Response> {
    let id = parse_id(&id)?;
    let params = query_params(&uri);
    let slot = match query_get(&params, "slot") {
        None => 1,
        Some("1") => 1,
        Some("2") => 2,
        Some(_) => return Err(ApiError::bad_request("slot must be 1 or 2")),
    };
    let _guard = crate::db::device_write_lock(id).lock_owned().await;
    let dev = get_device_or_404(&state, id)?;
    validate_expected_query(&dev, &uri)?;
    let slot_s = slot.to_string();
    let outcome = state
        .ctrl
        .call(&dev.to_target(), "readcard", &[&slot_s])
        .await
        .map_err(ctrl_error_to_api)?;
    let identity_verified = verify_manual_read(&state, &dev, &outcome).await?;
    let now = now_ts();
    saved_for_device(state.db.touch_instance(&dev, now, "probe"))?;
    // readcard 顺带回写该槽状态/PLMN/号码（防御性解析，缺失不清空；
    // NOSIM 类状态由此落库，号码 API 随即标记不可用，复核 05）
    let upd = parse_readcard_update(&outcome.value, slot);
    if upd != Default::default() {
        saved_for_device(state.db.update_instance_stat(&dev, &upd))?;
    }
    Ok(json_ok(json!({
        "ok": true,
        "deviceId": id,
        "instance_id": dev.instance_id,
        "identity_verified": identity_verified,
        "slot": slot,
        "code": outcome.code,
        "status": derived_status(now, now),
        "lastSeen": now,
        "card": mask_card_value(&outcome.value),
    })))
}

/// POST /api/devices/{id}/ping -> ping
/// 成功 touch lastSeen 返回 online 派生；失败真实状态码且不更新
/// lastSeen（设备随后按窗口自然转 offline，修永不离线）。
async fn device_ping(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = client_ip(&addr);
    let id = parse_id(&id)?;
    let _guard = crate::db::device_write_lock(id).lock_owned().await;
    let dev = get_device_or_404(&state, id)?;
    crate::comm_routes::verify_instance(&dev, &parse_body(&body)?)?;
    match state.ctrl.call(&dev.to_target(), "ping", &[]).await {
        Ok(outcome) => {
            let identity_verified = verify_response_identity(&state, &dev, &outcome)?;
            let now = now_ts();
            saved_for_device(state.db.touch_instance(&dev, now, "probe"))?;
            audit(&state, "ping", Some(id), &ip, "ok");
            Ok(json_ok(json!({
                "ok": true,
                "deviceId": id,
        "instance_id": dev.instance_id,
        "identity_verified": identity_verified,
                "code": outcome.code,
                "status": derived_status(now, now),
                "lastSeen": now,
                "value": redact_value(&outcome.value),
            })))
        }
        Err(e) => {
            audit(
                &state,
                "ping",
                Some(id),
                &ip,
                &format!("failed: {}", ctrl_error_detail(&e)),
            );
            Err(ctrl_error_to_api(e))
        }
    }
}

// ---------- Top5 #5 HTTP 日志只读三件套 ----------
// 只读：不提供 clearhttplog（清空类明确不做）。
// 读取记审计；返回内容脱敏（URL 中 token/password/key 类参数打码）。

/// GET /api/devices/{id}/http-log/switch -> askreqlog
async fn http_log_switch(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    Path(id): Path<String>,
    uri: Uri,
) -> ApiResult<Response> {
    let ip = client_ip(&addr);
    let id = parse_id(&id)?;
    let _guard = crate::db::device_write_lock(id).lock_owned().await;
    let dev = get_device_or_404(&state, id)?;
    validate_expected_query(&dev, &uri)?;
    match state.ctrl.call(&dev.to_target(), "askreqlog", &[]).await {
        Ok(outcome) => {
            let identity_verified = verify_manual_read(&state, &dev, &outcome).await?;
            saved_for_device(state.db.touch_instance(&dev, now_ts(), "probe"))?;
            audit(&state, "http_log_switch_read", Some(id), &ip, "ok");
            Ok(json_ok(json!({
                "ok": true,
                "deviceId": id,
        "instance_id": dev.instance_id,
        "identity_verified": identity_verified,
                "code": outcome.code,
                "value": redact_value(&outcome.value),
            })))
        }
        Err(e) => {
            audit(
                &state,
                "http_log_switch_read",
                Some(id),
                &ip,
                &format!("failed: {}", ctrl_error_detail(&e)),
            );
            Err(ctrl_error_to_api(e))
        }
    }
}

/// GET /api/devices/{id}/http-log/count -> askhttplogcnt
/// val 可能是 "{\"ok\":1,\"err\":1}" 字符串，尽量解析为 count 对象。
async fn http_log_count(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    Path(id): Path<String>,
    uri: Uri,
) -> ApiResult<Response> {
    let ip = client_ip(&addr);
    let id = parse_id(&id)?;
    let _guard = crate::db::device_write_lock(id).lock_owned().await;
    let dev = get_device_or_404(&state, id)?;
    validate_expected_query(&dev, &uri)?;
    match state
        .ctrl
        .call(&dev.to_target(), "askhttplogcnt", &[])
        .await
    {
        Ok(outcome) => {
            let identity_verified = verify_manual_read(&state, &dev, &outcome).await?;
            saved_for_device(state.db.touch_instance(&dev, now_ts(), "probe"))?;
            audit(&state, "http_log_count_read", Some(id), &ip, "ok");
            let count = match &outcome.value {
                Value::String(s) => serde_json::from_str::<Value>(s.trim())
                    .map(|v| redact_value(&v))
                    .unwrap_or_else(|_| redact_value(&outcome.value)),
                other => redact_value(other),
            };
            Ok(json_ok(json!({
                "ok": true,
                "deviceId": id,
        "instance_id": dev.instance_id,
        "identity_verified": identity_verified,
                "code": outcome.code,
                "count": count,
                "value": redact_value(&outcome.value),
            })))
        }
        Err(e) => {
            audit(
                &state,
                "http_log_count_read",
                Some(id),
                &ip,
                &format!("failed: {}", ctrl_error_detail(&e)),
            );
            Err(ctrl_error_to_api(e))
        }
    }
}

/// GET /api/devices/{id}/http-log/{index}?kind=ok|err -> askhttplog
/// 设备侧 p1=ok|err、p2=index；kind 缺省 err（转发失败排障为主）。
/// index 校验 0..=99999。返回内容脱敏 + 记审计。
async fn http_log_entry(
    State(state): State<Arc<AppState>>,
    addr: ClientIp,
    Path((id, index)): Path<(String, String)>,
    uri: Uri,
) -> ApiResult<Response> {
    let ip = client_ip(&addr);
    let id = parse_id(&id)?;
    let index: i64 = index
        .trim()
        .parse()
        .ok()
        .filter(|i| (0..=99999).contains(i))
        .ok_or_else(|| ApiError::bad_request("index 不合法"))?;
    let params = query_params(&uri);
    let kind = query_get(&params, "kind")
        .or_else(|| query_get(&params, "type"))
        .unwrap_or("err")
        .to_ascii_lowercase();
    if kind != "ok" && kind != "err" {
        return Err(ApiError::bad_request("kind 必须为 ok 或 err"));
    }
    let _guard = crate::db::device_write_lock(id).lock_owned().await;
    let dev = get_device_or_404(&state, id)?;
    validate_expected_query(&dev, &uri)?;
    let index_s = index.to_string();
    match state
        .ctrl
        .call(&dev.to_target(), "askhttplog", &[&kind, &index_s])
        .await
    {
        Ok(outcome) => {
            let identity_verified = verify_manual_read(&state, &dev, &outcome).await?;
            saved_for_device(state.db.touch_instance(&dev, now_ts(), "probe"))?;
            // v5.1.1（08）：日志末尾无记录不是网关错误。
            if outcome.no_record {
                audit(
                    &state,
                    "http_log_entry_read",
                    Some(id),
                    &ip,
                    &format!("kind={kind} index={index} no_record"),
                );
                return Ok(json_ok(json!({
                    "ok": true,
                    "deviceId": id,
        "instance_id": dev.instance_id,
        "identity_verified": identity_verified,
                    "kind": kind,
                    "index": index,
                    "code": 200,
                    "no_record": true,
                    "entry": "",
                    "message": "无记录（已到日志末尾）",
                })));
            }
            audit(
                &state,
                "http_log_entry_read",
                Some(id),
                &ip,
                &format!("kind={kind} index={index} ok"),
            );
            Ok(json_ok(json!({
                "ok": true,
                "deviceId": id,
        "instance_id": dev.instance_id,
        "identity_verified": identity_verified,
                "kind": kind,
                "index": index,
                "code": outcome.code,
                "no_record": false,
                "entry": redact_value(&outcome.value),
            })))
        }
        Err(e) => {
            audit(
                &state,
                "http_log_entry_read",
                Some(id),
                &ip,
                &format!(
                    "kind={kind} index={index} failed: {}",
                    ctrl_error_detail(&e)
                ),
            );
            Err(ctrl_error_to_api(e))
        }
    }
}
