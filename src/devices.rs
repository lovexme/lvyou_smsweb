//! 阶段1 B路：设备基础数据层。
//!
//! 职责：设备记录模型、base_url 构造、在线状态派生、DeviceTarget 转换、
//! CtrlError -> ApiError 映射、隐私/日志脱敏、stat 回写字段的防御性解析。
//! 路由在 `device_routes.rs`，落库在 `db.rs`，设备协议在 `ctrl.rs`（A路）。
//!
//! 凭据安全（设计约束，勿弱化）：
//! - API 永不返回 `passwd` / `token`（`to_api_json` 不含这两字段，
//!   契约 contract.md §0.5 红线）。
//! - 现阶段兼容原版 schema：`devices.passwd` / `devices.token` 为明文列
//!   （Digest 协议需要明文可用），靠 DB 文件 0600 + 目录权限兜底
//!   （db.rs `Db::open` 收紧 0600）。加密落库（密钥托管/轮换）为待定项，
//!   未定版前不得假装已加密，也不得把明文凭据写进审计 detail / 日志 /
//!   错误响应。
//! - 扫描落库必须保存**实际探测成功的凭据**（修原版 F-04：探测用传入
//!   凭据、落库写死 admin/admin）。扫描本身属后续阶段，此处先立约束：
//!   后续扫描实现调用 `Db::insert_device` 时，`NewDevice.user/passwd`
//!   必须是探测成功的那组，重扫不得用默认凭据覆盖已存非默认凭据。

use crate::ctrl::{CtrlError, CtrlOutcome, DeviceTarget};
use crate::error::ApiError;
use axum::http::StatusCode;
use serde_json::{json, Value};

/// 在线派生窗口（秒）：`lastSeen` 距今 <= 300s 视为 online，否则 offline。
/// 修原版 F-03「status 只置 online 永不 offline、在线数虚高」：列表仍是
/// 纯 DB 读不主动探测（原版一致），在线与否由最近一次成功接触时间派生。
/// 成功接触 = ping / stat / readcard 成功时 `touch_last_seen`
/// （source=probe），或 v1.2 起 998/100 推送心跳 touch
/// （source=heartbeat，同步 last_heartbeat_ts）。
/// 300s 取值：足够覆盖单台手动探活后的查看间隔，又不至于把已掉线设备
/// 长时间报在线；998 默认 110s 周期下 300s 约容忍漏 2 次心跳。
///
/// 在线派生与 BMHEARTBEATWINDOWSECS 的融合（v1.2 A路最小改动）：
/// 配置值存 Config.heartbeat_window_secs 并在 GET /api/push/status
/// 暴露；设备列表/详情/计数/metrics 的派生仍统一走本常量 300，
/// 默认配置（300）下两者一致。改配置不改派生窗口——派生签名
/// （to_api_json/list_devices/platform 计数）跨多路文件，低风险
/// 接配置需协调者统一改签名；届时用 derived_status_with_window
/// 替换各调用点即可（已预留）。心跳 touch 更新 lastSeen 本身
/// 与窗口取值无关，改窗口只影响「多久算离线」的判定阈值。
pub const ONLINE_WINDOW_SECS: i64 = 300;

/// 设备行（原版 devices 表 + 阶段1 新增 port 列）。
/// `passwd` / `token` 只供进程内构造 DeviceTarget，永不进 API 响应；
/// Debug 手写脱敏，避免日志误打明文凭据。
#[derive(Clone)]
pub struct DeviceRecord {
    pub id: i64,
    /// v5.1.1（复核 01）：每次登记生成的不可复用实例标识。
    /// 整数 id 删除后可被新设备复用，instance_id 不会；预览/批量
    /// 执行前必须核对它（+硬件标识），防旧预览写到替换后的设备。
    /// 同一设备重扫更新同一行时不变；硬件身份冲突时轮换（scan_routes）。
    pub instance_id: String,
    pub dev_id: String,
    pub grp: String,
    pub ip: String,
    pub port: i64,
    pub mac: String,
    pub user: String,
    pub passwd: String,
    /// DB 中存的 status（兼容原版列）；API 展示一律用派生状态，
    /// 不直接回这个值（原版永不写 offline，不可信）。
    pub status_stored: String,
    pub last_seen: i64,
    pub sim1number: String,
    pub sim1operator: String,
    pub sim1signal: i64,
    /// 卡槽原始状态（stat slotInfo.slot1_sta：OK/NOSIM/POWOFF/NS/PIN/LT），
    /// 空串=从未取到。号码可用性由此 + 在线派生（sim_availability）。
    pub sim1_status: String,
    pub sim1_plmn: String,
    pub sim2number: String,
    pub sim2operator: String,
    pub sim2signal: i64,
    pub sim2_status: String,
    pub sim2_plmn: String,
    pub token: String,
    /// 硬件型号（stat hwVer 拆分，如 X31）；拆不出为空。
    pub model: String,
    /// 固件版本（stat hwVer 拆分，如 v126；拆不出为原值）。
    pub firmware_version: String,
    /// 当前连接 WiFi SSID（stat wifi.ssid，URL 解码后）；空=未连接/未知。
    pub current_wifi: String,
    /// 当前 WiFi 信号百分比 0~99（stat wifi.dbm）；0=未知/未连接。
    pub wifi_signal: i64,
    pub alias: String,
    pub created: String,
    /// v1.2 A路：最近一次成功接触来源 heartbeat/probe/scan，
    /// 空串=从未接触或旧库未标记。API 暴露 lastSeenSource。
    pub last_seen_source: String,
    /// v1.2 A路：最近一次 998/100 心跳时间（秒），0=从未收到。
    /// API 暴露 lastHeartbeatTs。
    pub last_heartbeat_ts: i64,
    /// v5.2.1 P0-2：扫描无身份佐证登记/轮换后为 true，
    /// API 暴露 identityUnconfirmed，前端标「身份未确认」。
    pub identity_unconfirmed: bool,
}

impl std::fmt::Debug for DeviceRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceRecord")
            .field("id", &self.id)
            .field("instance_id", &self.instance_id)
            .field("dev_id", &self.dev_id)
            .field("grp", &self.grp)
            .field("ip", &self.ip)
            .field("port", &self.port)
            .field("mac", &self.mac)
            .field("user", &self.user)
            .field("passwd", &"***")
            .field("status_stored", &self.status_stored)
            .field("last_seen", &self.last_seen)
            .field("token", &"***")
            .field("model", &self.model)
            .field("firmware_version", &self.firmware_version)
            .field("current_wifi", &self.current_wifi)
            .field("alias", &self.alias)
            .field("created", &self.created)
            .field("last_seen_source", &self.last_seen_source)
            .field("last_heartbeat_ts", &self.last_heartbeat_ts)
            .field("identity_unconfirmed", &self.identity_unconfirmed)
            .finish_non_exhaustive()
    }
}

/// 新设备入库参数（扫描/手动添加共用；扫描属后续阶段，先立接口）。
/// `user/passwd` 必须是实际探测成功的凭据（见模块头 F-04 约束），
/// 不得写死默认凭据冒充。
#[derive(Clone, Debug, Default)]
pub struct NewDevice {
    pub dev_id: String,
    pub grp: String,
    pub ip: String,
    /// 0 或 80 表示默认 HTTP 端口。
    pub port: i64,
    pub mac: String,
    pub user: String,
    pub passwd: String,
    pub alias: String,
}

/// stat 成功后可回写 DB 的字段（防御性解析结果）。
/// 全部 Option：字段缺失/为空/类型不对一律 None，回写时不清空旧值。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatUpdate {
    pub sim1number: Option<String>,
    pub sim1operator: Option<String>,
    pub sim1signal: Option<i64>,
    /// 卡槽原始状态大写（OK/NOSIM/POWOFF/NS/PIN/LT 等），见 DeviceRecord。
    pub sim1_status: Option<String>,
    pub sim1_plmn: Option<String>,
    pub sim2number: Option<String>,
    pub sim2operator: Option<String>,
    pub sim2signal: Option<i64>,
    pub sim2_status: Option<String>,
    pub sim2_plmn: Option<String>,
    /// 硬件型号（hwVer 拆分）；拆不出 None。
    pub model: Option<String>,
    /// 固件版本（hwVer 拆分后，如 v126；拆不出为原值）。
    pub firmware_version: Option<String>,
    /// 当前 WiFi SSID（已 URL 解码）。Some("") 是显式「未连接」，
    /// 回写时清空旧值（与其它字段缺失不清空不同，见 db.rs）。
    pub current_wifi: Option<String>,
    /// 当前 WiFi 信号百分比；Some(0) 同为显式未连接。
    pub wifi_signal: Option<i64>,
}

/// 设备 base_url：IPv6 加方括号（修原版 `http://fd00::1/...` 必坏，
/// device-protocol.md §1.2），port 非 80（且合法）时带端口。
/// ip 原样取自 DB，不做 DNS 解析（主机名应由 ctrl 层 SSRF 白名单拒绝）。
pub fn base_url(ip: &str, port: i64) -> String {
    let ip = ip.trim();
    let host = if ip.contains(':') && !ip.starts_with('[') {
        format!("[{ip}]")
    } else {
        ip.to_string()
    };
    if (1..=65535).contains(&port) && port != 80 {
        format!("http://{host}:{port}")
    } else {
        format!("http://{host}")
    }
}

/// 在线状态派生：lastSeen 在 ONLINE_WINDOW_SECS 窗口内 online，否则
/// offline（含从未接触 lastSeen=0）。lastSeen 在未来（时钟偏差）按
/// online 处理，避免刚探活完就报离线。
pub fn derived_status(last_seen: i64, now: i64) -> &'static str {
    derived_status_with_window(last_seen, now, ONLINE_WINDOW_SECS)
}

/// 指定窗口的在线派生（v1.2 A路预留：协调者把
/// BMHEARTBEATWINDOWSECS 接入派生时各调用点改走此函数；
/// window<=0 回落 ONLINE_WINDOW_SECS 防误配全离线）。
pub fn derived_status_with_window(last_seen: i64, now: i64, window_secs: i64) -> &'static str {
    let window = if window_secs > 0 {
        window_secs
    } else {
        ONLINE_WINDOW_SECS
    };
    if last_seen > 0 && now - last_seen <= window {
        "online"
    } else {
        "offline"
    }
}

impl DeviceRecord {
    pub fn base_url(&self) -> String {
        base_url(&self.ip, self.port)
    }

    pub fn derived_status(&self, now: i64) -> &'static str {
        self.derived_status_window(now, ONLINE_WINDOW_SECS)
    }

    pub fn derived_status_window(&self, now: i64, window_secs: i64) -> &'static str {
        if self.ip.starts_with("__stale_") || self.last_seen_source == IDENTITY_CONFLICT { "offline" } else { derived_status_with_window(self.last_seen, now, window_secs) }
    }

    /// 转 ctrl 层目标。user/passwd 为空时回落原版默认 admin/admin
    /// （兼容存量空凭据行，contract.md §1.6/§3.3）；新入库行应存
    /// 探测凭据，不应依赖此回落。token 空 -> None，由 ctrl 层抓取。
    pub fn to_target(&self) -> DeviceTarget {
        let user = self.user.trim();
        DeviceTarget {
            base_url: self.base_url(),
            user: if user.is_empty() {
                "admin".to_string()
            } else {
                user.to_string()
            },
            // 只用 trim 判断旧行是否为空，非空密码需与设备认证时完全一致。
            password: if self.passwd.trim().is_empty() {
                "admin".to_string()
            } else {
                self.passwd.clone()
            },
            token: {
                let t = self.token.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            },
        }
    }

    /// API Device 对象（contract.md §0.5 字段集 + port + v5.1.1 扩展）。
    /// 不含 passwd/token。status 为派生值；grp 空回填 "auto"。
    /// v5.1.1 字段：instance_id/instanceId（不可复用登记标识）、
    /// model/firmware（hwVer 拆分，firmwareVersion 同 firmware，
    /// hwVer 为 model+firmware 重组或原值）、current_wifi/currentWifi
    /// （wifiName 同值，兼容原版字段名）、wifi_signal（wifiDbm 为其
    /// 字符串形态，0 时 ""）、signal（两槽信号百分比最大值）、
    /// plmn/operator（优先 sim1，无 plmn 时 sim2；operator 为同槽
    /// 运营商名，无映射可空但 plmn 有值）、sims.simX 增
    /// plmn/status（原始卡槽状态）/sim_status/available。
    /// sim_status 取值：ok/nosim/offline/noservice/pin/limited/unknown
    /// （见 sim_availability）；available=false 的号码不得作发送候选。
    pub fn to_api_json(&self, now: i64) -> Value {
        self.to_api_json_with_window(now, ONLINE_WINDOW_SECS)
    }

    pub fn to_api_json_with_window(&self, now: i64, window_secs: i64) -> Value {
        let online = self.derived_status_window(now, window_secs) == "online";
        let sim = |number: &str, operator: &str, signal: i64, status: &str, plmn: &str| {
            let label = if !number.is_empty() {
                number
            } else if !operator.is_empty() {
                operator
            } else {
                "SIM"
            };
            let (sim_status, available) = sim_availability(status, online);
            json!({
                "number": number,
                "operator": operator,
                "plmn": plmn,
                "signal": signal,
                "label": label,
                "status": status,
                "sim_status": sim_status,
                "available": available,
            })
        };
        // 存量行 firmware_version 可能是未拆的 hwVer 原值（如 X31v126）：
        // model 为空时现场拆分展示，不改库。
        let (model, firmware) = if self.model.trim().is_empty() {
            match split_hw_ver(&self.firmware_version) {
                (Some(m), Some(f)) => (m, f),
                _ => (String::new(), self.firmware_version.clone()),
            }
        } else {
            (self.model.clone(), self.firmware_version.clone())
        };
        let hw_ver = if !model.is_empty() && !firmware.is_empty() {
            format!("{model}{firmware}")
        } else {
            firmware.clone()
        };
        let (plmn, operator) = if !self.sim1_plmn.trim().is_empty() {
            (
                self.sim1_plmn.clone(),
                if self.sim1operator.trim().is_empty() {
                    self.sim2operator.clone()
                } else {
                    self.sim1operator.clone()
                },
            )
        } else {
            (self.sim2_plmn.clone(), self.sim2operator.clone())
        };
        json!({
            "id": self.id,
            "instance_id": self.instance_id,
            "instanceId": self.instance_id,
            "devId": self.dev_id,
            "alias": self.alias,
            "grp": if self.grp.trim().is_empty() { "auto" } else { self.grp.trim() },
            "ip": self.ip,
            "port": if self.port == 0 { 80 } else { self.port },
            "mac": self.mac,
            "status": self.derived_status_window(now, window_secs),
            "lastSeen": self.last_seen,
            "lastSeenSource": self.last_seen_source,
            "lastHeartbeatTs": self.last_heartbeat_ts,
            "identityUnconfirmed": self.identity_unconfirmed,
            "identity_unconfirmed": self.identity_unconfirmed,
            "identity_conflict": self.last_seen_source == IDENTITY_CONFLICT,
            "created": self.created,
            "model": model,
            "firmware": firmware,
            "firmwareVersion": firmware,
            "hwVer": hw_ver,
            "current_wifi": self.current_wifi,
            "currentWifi": self.current_wifi,
            "wifiName": self.current_wifi,
            "wifi_signal": self.wifi_signal,
            "wifiDbm": if self.wifi_signal > 0 { self.wifi_signal.to_string() } else { String::new() },
            "signal": self.sim1signal.max(self.sim2signal),
            "plmn": plmn,
            "operator": operator,
            "sims": {
                "sim1": sim(&self.sim1number, &self.sim1operator, self.sim1signal, &self.sim1_status, &self.sim1_plmn),
                "sim2": sim(&self.sim2number, &self.sim2operator, self.sim2signal, &self.sim2_status, &self.sim2_plmn),
            },
        })
    }

    /// 预览身份核对（复核 01，B 路执行前调用）：instance_id 必须
    /// 非空且相等；硬件标识（dev_id/mac/ip）凡期望值非空者必须与
    /// 当前行相等（mac 大小写不敏感），期望为空跳过该项。
    /// 任一冲突返回 false，调用方应要求重新预览，不得执行。
    pub fn identity_matches(
        &self,
        instance_id: &str,
        dev_id: Option<&str>,
        mac: Option<&str>,
        ip: Option<&str>,
    ) -> bool {
        if instance_id.trim().is_empty() || self.instance_id != instance_id.trim() {
            return false;
        }
        let eq = |expected: Option<&str>, actual: &str| match expected {
            Some(v) if !v.trim().is_empty() => v.trim() == actual.trim(),
            _ => true,
        };
        let mac_ok = match mac {
            Some(v) if !v.trim().is_empty() => v.trim().eq_ignore_ascii_case(self.mac.trim()),
            _ => true,
        };
        eq(dev_id, &self.dev_id) && mac_ok && eq(ip, &self.ip)
    }
}

/// Physical evidence from a device response. Scan records may use the IP
/// address as an identity placeholder when legacy firmware omits devId.
fn extract_dev_ids(v: &Value) -> Vec<String> {
    let Some(obj) = v.as_object() else { return Vec::new(); };
    ["devId", "DEV_ID", "dev_id", "deviceId"].iter().filter_map(|key| {
        match obj.get(*key) {
            Some(Value::String(s)) => {
                let s = s.trim();
                (!s.is_empty() && s.chars().count() <= 128 && !s.chars().any(char::is_control)).then(||s.to_owned())
            }
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => None,
        }
    }).collect()
}

pub(crate) fn extract_consistent_dev_id(values: &[&Value]) -> Result<Option<String>, ()> {
    let ids: Vec<_> = values.iter().flat_map(|value| extract_dev_ids(value)).collect();
    let Some(first) = ids.first() else { return Ok(None); };
    if ids.iter().any(|id| id != first) { return Err(()); }
    Ok(Some(first.clone()))
}

pub(crate) const IDENTITY_CONFLICT: &str = "identity_conflict";

/// Check the actual response BEFORE using any data or refreshing online state.
/// Explicit mismatches quarantine the saved endpoint, never silently rebind it.
/// Legacy firmware may omit identity; reachability alone is not verified identity.
/// A previously quarantined endpoint requires an explicit rescan. Old
/// in-flight matching replies cannot clear a newly observed conflict.
pub(crate) fn verify_response_identity(
    state: &crate::AppState,
    dev: &DeviceRecord,
    outcome: &CtrlOutcome,
) -> Result<bool, ApiError> {
    verify_reported_identity(state, dev, &[&outcome.raw, &outcome.value])
}

/// Same rule for authenticated Digest endpoints whose JSON data contains DEV_ID.
pub(crate) fn verify_reported_identity(
    state: &crate::AppState,
    dev: &DeviceRecord,
    values: &[&Value],
) -> Result<bool, ApiError> {
    let stored = dev.dev_id.trim();
    let known = !stored.is_empty() && stored != dev.ip;
    let ids: Vec<_> = values.iter().flat_map(|value| extract_dev_ids(value)).collect();
    let contradictory = ids.first().is_some_and(|first| ids.iter().any(|id| id != first));
    let mismatch = contradictory || (known && ids.iter().any(|id| id != stored));
    let matched = known && !mismatch && ids.iter().any(|id| id == stored);
    let db_err = |_| ApiError::internal("无法确认设备身份");
    if mismatch {
        if state.db.mark_identity_conflict(dev).map_err(db_err)? {
            state.ctrl.clear_cached_token(&dev.to_target());
        }
        return Err(ApiError::new(StatusCode::CONFLICT,
            "设备实际身份与登记不一致，已暂停该地址操作，请重新扫描确认"));
    }
    let current = state.db.get_device(dev.id).map_err(db_err)?
        .filter(|current| current.instance_id == dev.instance_id && current.ip == dev.ip
            && current.port == dev.port && current.dev_id == dev.dev_id
            && current.user == dev.user && current.passwd == dev.passwd)
        .ok_or_else(|| ApiError::new(StatusCode::CONFLICT, "设备已变化，请重新选择"))?;
    if current.last_seen_source == IDENTITY_CONFLICT {
        return Err(ApiError::new(StatusCode::CONFLICT,
            "设备身份冲突尚未解除，请重新扫描确认"));
    }
    Ok(matched)
}

/// Before sending a command whose response does not necessarily carry an
/// identity, query the cheap ping command. Unavailable legacy ping does not
/// prove identity (false), but retains prior compatibility. Explicit mismatch
/// and already-quarantined endpoints fail closed.
pub(crate) async fn verify_physical_target(
    state: &crate::AppState,
    dev: &DeviceRecord,
) -> Result<bool, ApiError> {
    fn unsupported(error: &CtrlError) -> bool {
        match error {
            CtrlError::Http { status: 404 | 405 | 501, .. } => true,
            CtrlError::BusinessFailed { code: None | Some(101), .. } => true,
            // Some old Digest-only firmware returns HTML or no TOKEN for
            // passwdMgr. A subsequent authenticated legacy request still
            // enforces the existing Digest verification; this is not a
            // positive identity verification.
            CtrlError::Malformed(detail) => detail.contains("passwdMgr"),
            _ => false,
        }
    }
    let ping = state.ctrl.call(&dev.to_target(), "ping", &[]).await;
    match &ping {
        Ok(outcome) if !extract_dev_ids(&outcome.raw).is_empty() || !extract_dev_ids(&outcome.value).is_empty() => {
            if verify_response_identity(state, dev, outcome)? { return Ok(true); }
        },
        Ok(_) => {}
        Err(e) if unsupported(e) => {}
        Err(e) => return Err(ctrl_error_to_api(e.clone())),
    }
    // A functioning ping can omit devId on legacy firmware. Try one
    // read-only stat before a sensitive operation instead of treating
    // silence as a proven identity. This does not affect periodic probes.
    match state.ctrl.call(&dev.to_target(), "stat", &[]).await {
        Ok(outcome) => verify_response_identity(state, dev, &outcome),
        Err(e) if unsupported(&e) => {
            let current = state.db.get_device(dev.id)
                .map_err(|_| ApiError::internal("无法确认设备身份"))?
                .filter(|current| current.instance_id == dev.instance_id && current.ip == dev.ip
                    && current.port == dev.port && current.dev_id == dev.dev_id
                    && current.user == dev.user && current.passwd == dev.passwd)
                .ok_or_else(|| ApiError::new(StatusCode::CONFLICT,"设备已变化，请重新选择"))?;
            if current.last_seen_source == IDENTITY_CONFLICT {
                Err(ApiError::new(StatusCode::CONFLICT,"设备身份冲突尚未解除，请重新扫描确认"))
            } else {
                Ok(false)
            }
        }
        Err(e) => Err(ctrl_error_to_api(e)),
    }
}

/// CtrlError -> 对外中文 detail（不回显凭据；业务 detail 先脱敏截断）。
/// 批量 results 的 error 与单台 ApiError.detail 共用同一文案。
pub fn ctrl_error_detail(err: &CtrlError) -> String {
    match err {
        CtrlError::AuthFailed(_) => "设备认证失败，请检查设备账号密码".to_string(),
        CtrlError::BusinessFailed { code, detail } => {
            let detail = truncate_chars(&redact_sensitive_text(detail.trim()), 200);
            match (code, detail.is_empty()) {
                (Some(c), false) => format!("设备返回失败（code={c}）：{detail}"),
                (Some(c), true) => format!("设备返回失败（code={c}）"),
                (None, false) => format!("设备返回失败：{detail}"),
                (None, true) => "设备返回失败".to_string(),
            }
        }
        CtrlError::UnknownOutcome(_) => {
            "设备响应无法确认，结果未知，请勿重复操作，先核对设备状态".to_string()
        }
        CtrlError::Timeout => "设备响应超时".to_string(),
        CtrlError::Connect(_) => "无法连接设备，请确认设备在线且 IP 正确".to_string(),
        CtrlError::Http { status, .. } => format!("设备返回 HTTP {status}"),
        CtrlError::Malformed(_) => "设备返回格式异常，无法确认结果".to_string(),
        CtrlError::Blocked(detail) => {
            let detail = truncate_chars(&redact_sensitive_text(detail.trim()), 200);
            if detail.is_empty() {
                "设备 IP 不在允许的内网范围内".to_string()
            } else {
                detail
            }
        }
        CtrlError::ConfirmRequired => "该操作需要确认后才能执行（confirm:true）".to_string(),
    }
}

/// CtrlError -> ApiError 状态码映射（阶段1定版）：
/// Business/Unknown/Malformed/Auth/Connect/Http -> 502（上游设备问题），
/// Timeout -> 504，Blocked/ConfirmRequired -> 400（请求本身不被允许）。
/// 绝不 200 假成功（原版 P0-8 / F-01）。
pub fn ctrl_error_to_api(err: CtrlError) -> ApiError {
    let status = match &err {
        CtrlError::Timeout => StatusCode::GATEWAY_TIMEOUT,
        CtrlError::Blocked(_) | CtrlError::ConfirmRequired => StatusCode::BAD_REQUEST,
        CtrlError::AuthFailed(_)
        | CtrlError::BusinessFailed { .. }
        | CtrlError::UnknownOutcome(_)
        | CtrlError::Connect(_)
        | CtrlError::Http { .. }
        | CtrlError::Malformed(_) => StatusCode::BAD_GATEWAY,
    };
    ApiError::new(status, ctrl_error_detail(&err))
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

/// 敏感键名（小写匹配，长键优先，避免 access_token 只匹配到 token）。
const SENSITIVE_KEYS: &[&str] = &[
    "authorization",
    "access_token",
    "refresh_token",
    "api_key",
    "apikey",
    "password",
    "passwd",
    "secret",
    "token",
    "auth",
    "sign",
    "pwd",
    "wps",
    "key",
];

fn is_sensitive_key(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase().replace('-', "_");
    let normalized = k.replace('_', "");
    SENSITIVE_KEYS.contains(&k.as_str())
        || ["signkey", "sendkey", "devicekey"].iter().any(|suffix| {
            normalized.trim_end_matches(|c: char| c.is_ascii_digit()).ends_with(suffix)
        })
        || k.ends_with("_token")
        || k.ends_with("password")
        || k.ends_with("_secret")
        || k.ends_with("_key")
        || k.ends_with("token")
        || k.ends_with("secret")
}

/// 文本脱敏：打码 URL query / 表单 / JSON 风格的敏感参数值
/// （token/password/key 类），以及 `Bearer xxx`。
/// 用于 http-log 返回内容、错误 detail、审计 detail。
/// 例：`http://x/cb?token=abc&ok=1` -> `http://x/cb?token=***&ok=1`；
/// `{"password":"abc"}` -> `{"password":"***"}`。
/// The exact byte ranges masked by the text redactor, also used by config
/// preview guards so changes to a hidden credential can never slip through
/// when redaction rules evolve. Ranges are ordered and nonoverlapping.
pub(crate) fn sensitive_text_spans(input: &str) -> Vec<(String, std::ops::Range<usize>)> {
    let bytes = input.as_bytes();
    let lower = input.to_ascii_lowercase();
    let lb = lower.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < input.len() {
        // Bearer <token>
        if lb[i..].starts_with(b"bearer ") && (i == 0 || !is_word_byte(lb[i - 1])) {
            let mut j = i + "bearer ".len();
            while j < input.len() && bytes[j] == b' ' {
                j += 1;
            }
            let start = j;
            while j < input.len() && !is_value_delim(bytes[j]) {
                j += 1;
            }
            if j > start {
                spans.push(("bearer".to_owned(), start..j));
                i = j;
                continue;
            }
        }
        // 敏感键名 + (=|:) + 值
        let mut matched = false;
        if i == 0 || !is_word_byte(lb[i - 1]) {
            // Match the complete key, including compound keys handled by
            // structured redaction. Never match a substring inside a word.
            let encoded_boundary = i == 0 || matches!(bytes[i - 1], b'?' | b'&' | b';');
            let mut key_end = i;
            while key_end < bytes.len() {
                if is_word_byte(bytes[key_end]) || bytes[key_end] == b'-' {
                    key_end += 1;
                } else if encoded_boundary && bytes[key_end] == b'%' && key_end + 2 < bytes.len()
                    && bytes[key_end + 1].is_ascii_hexdigit() && bytes[key_end + 2].is_ascii_hexdigit() {
                    key_end += 3;
                } else { break; }
            }
            let raw_key = &input[i..key_end];
            // Only decode well-formed URL/form keys in their own boundary.
            // Do not percent-decode values or arbitrary JSON/log substrings.
            let encoded = encoded_boundary && raw_key.contains('%');
            let key = if encoded { crate::ctrl::pct_decode(raw_key) } else { raw_key.to_owned() };
            if key_end > i && is_sensitive_key(&key) {
                let mut k = key_end;
                while k < bytes.len() && matches!(bytes[k], b'"' | b'\'' | b' ' | b'\t') {
                    k += 1;
                }
                if k < bytes.len() && (bytes[k] == b'=' || (!encoded && bytes[k] == b':')) {
                    k += 1;
                    while k < bytes.len() && matches!(bytes[k], b' ' | b'\t') {
                        k += 1;
                    }
                    let quote = if k < bytes.len() && matches!(bytes[k], b'"' | b'\'') {
                        let q = bytes[k];
                        k += 1;
                        Some(q)
                    } else { None };
                    let authorization = key.eq_ignore_ascii_case("authorization");
                    // Preserve the Bearer scheme for diagnostics, but redact all
                    // token material. Digest/Basic credentials are redacted entirely.
                    if authorization && quote.is_none() && lb[k..].starts_with(b"bearer ") {
                        k += 7;
                    }
                    let start = k;
                    while k < bytes.len() {
                        let b = bytes[k];
                        if let Some(q) = quote {
                            if b == q { break; }
                            if b == b'\\' && k + 1 < bytes.len() {
                                k += 2;
                                continue;
                            }
                        } else if authorization {
                            if matches!(b, b'\r' | b'\n') { break; }
                        } else if is_value_delim(b) {
                            break;
                        }
                        k += 1;
                    }
                    if k > start {
                        spans.push((key.to_ascii_lowercase(), start..k));
                        i = k;
                        matched = true;
                    }
                }
            }
        }
        if matched {
            continue;
        }
        // 按 char 推进，避免切碎多字节字符
        let ch_len = input[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        i += ch_len;
    }
    spans
}

pub fn redact_sensitive_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    for (_, span) in sensitive_text_spans(input) {
        out.push_str(&input[pos..span.start]);
        out.push_str("***");
        pos = span.end;
    }
    out.push_str(&input[pos..]);
    out
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

fn is_value_delim(b: u8) -> bool {
    matches!(
        b,
        b'&' | b' '
            | b'\t'
            | b'\r'
            | b'\n'
            | b'"'
            | b'\''
            | b'<'
            | b'>'
            | b','
            | b';'
            | b'}'
            | b']'
            | b')'
    )
}

/// 递归脱敏 JSON：敏感键的值整体打码，字符串值做文本脱敏。
/// 用于 http-log / wifi 列表（可能含 WiFi 密码）/ ctrl value 回显。
pub fn redact_value(value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(redact_sensitive_text(s)),
        Value::Array(items) => Value::Array(items.iter().map(redact_value).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    if is_sensitive_key(k) {
                        (k.clone(), Value::String("***".to_string()))
                    } else {
                        (k.clone(), redact_value(v))
                    }
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// 标识符脱敏展示：保留尾 4 位（ICCID/IMSI），短值全打码。
pub fn mask_identifier(s: &str) -> String {
    let chars: Vec<char> = s.trim().chars().collect();
    if chars.len() <= 4 {
        return "****".to_string();
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("****{tail}")
}

/// 卡信息脱敏：ICCID/IMSI 类键保留尾 4，其余走通用脱敏。
pub fn mask_card_value(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(mask_card_value).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    let lk = k.to_ascii_lowercase();
                    if lk.contains("iccid") || lk.contains("imsi") {
                        let raw = match v {
                            Value::String(s) => s.clone(),
                            Value::Number(n) => n.to_string(),
                            _ => String::new(),
                        };
                        (k.clone(), Value::String(mask_identifier(&raw)))
                    } else if is_sensitive_key(k) {
                        (k.clone(), Value::String("***".to_string()))
                    } else {
                        (k.clone(), mask_card_value(v))
                    }
                })
                .collect(),
        ),
        Value::String(s) => Value::String(redact_sensitive_text(s)),
        other => other.clone(),
    }
}

/// askwfstore 返回值 -> WiFi 列表（防御性归一 + 脱敏）。
/// 设备 val 形态未真机验证：可能是数组、{list:[...]}、单个对象或
/// 字符串。无法识别时返回空数组由调用方决定是否报错，不冒充数据。
/// 列表内 password/pwd 类字段一律打码（WiFi 密码不出 API）。
pub fn extract_wifi_list(value: &Value) -> Value {
    let list: Vec<Value> = match value {
        Value::Array(items) => items.clone(),
        Value::Object(map) => {
            let mut found = None;
            for key in ["wifilist", "wifiList", "list", "items", "data", "val"] {
                if let Some(Value::Array(items)) = map.get(key) {
                    found = Some(items.clone());
                    break;
                }
            }
            match found {
                Some(items) => items,
                None if !map.is_empty() => vec![value.clone()],
                None => Vec::new(),
            }
        }
        // askwfstore 的 val 可能是 JSON 数组字符串（需二次解析）
        Value::String(s) if s.trim_start().starts_with('[') || s.trim_start().starts_with('{') => {
            match serde_json::from_str::<Value>(s.trim()) {
                Ok(parsed) => return extract_wifi_list(&parsed),
                Err(_) => Vec::new(),
            }
        }
        Value::String(s) if !s.trim().is_empty() => s
            .split(|c| c == '\n' || c == ',')
            .map(|x| x.trim())
            .filter(|x| !x.is_empty())
            .map(|ssid| json!({ "ssid": ssid }))
            .collect(),
        _ => Vec::new(),
    };
    redact_value(&Value::Array(list))
}

fn value_to_nonempty_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                None
            } else {
                Some(s.to_string())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn value_to_signal(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => {
            // 容忍 "-70dBm" / "信号:-70" 类带单位字符串：取首个整数。
            let s = s.trim();
            let bytes = s.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i].is_ascii_digit()
                    || (bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit())
                {
                    let start = i;
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                    return s[start..i].parse::<i64>().ok();
                }
                i += 1;
            }
            None
        }
        _ => None,
    }
}

/// 在对象（含一层嵌套 data/stat/sims/sim1/sim2）里按候选键名找值。
fn find_field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let obj = value.as_object()?;
    for key in keys {
        if let Some(v) = obj.get(*key) {
            return Some(v);
        }
    }
    // 大小写不敏感兜底
    for (k, v) in obj {
        if keys.iter().any(|key| key.eq_ignore_ascii_case(k)) {
            return Some(v);
        }
    }
    for nest in ["data", "stat", "val", "result", "slotInfo"] {
        if let Some(inner) = obj.get(nest) {
            if let Some(v) = find_field(inner, keys) {
                return Some(v);
            }
        }
    }
    None
}

fn sim_field<'a>(
    value: &'a Value,
    slot: u8,
    flat_keys: &[&str],
    nested_keys: &[&str],
) -> Option<&'a Value> {
    if let Some(v) = find_field(value, flat_keys) {
        return Some(v);
    }
    // sims.sim1.number / sim1.number 形态
    let slot_key = format!("sim{slot}");
    let containers: Vec<&Value> = {
        let mut cs = Vec::new();
        if let Some(obj) = value.as_object() {
            if let Some(sims) = obj.get("sims") {
                if let Some(s) = sims.get(&slot_key) {
                    cs.push(s);
                }
            }
            if let Some(s) = obj.get(&slot_key) {
                cs.push(s);
            }
            for nest in ["data", "stat", "val"] {
                if let Some(inner) = obj.get(nest) {
                    if let Some(sims) = inner.get("sims") {
                        if let Some(s) = sims.get(&slot_key) {
                            cs.push(s);
                        }
                    }
                    if let Some(s) = inner.get(&slot_key) {
                        cs.push(s);
                    }
                }
            }
        }
        cs
    };
    for c in containers {
        if let Some(v) = find_field(c, nested_keys) {
            return Some(v);
        }
    }
    None
}

/// 拆 stat hwVer（硬件型号+固件版本拼接，如 X31v126 -> X31 / v126；
/// 亦容忍 X31_v126、X31-v126、X31 v126）。规则：型号 = 字母开头、
/// 含数字的字母数字段；固件 = v/V + 数字开头的版本段。
/// 拆不出返回 (None, Some(原值))（原值非空时），调用方 firmware=原值、
/// model 留空，不编造型号。空串返回 (None, None)。
pub fn split_hw_ver(raw: &str) -> (Option<String>, Option<String>) {
    let raw = raw.trim();
    if raw.is_empty() {
        return (None, None);
    }
    let bytes = raw.as_bytes();
    // 找固件段起点：v/V 且后跟数字，且前面是型号段（字母数字/_/-/空格）
    for i in 1..bytes.len() {
        if (bytes[i] == b'v' || bytes[i] == b'V')
            && i + 1 < bytes.len()
            && bytes[i + 1].is_ascii_digit()
        {
            let model_part = raw[..i].trim_end_matches(['_', '-', ' ']);
            let fw_part = &raw[i..];
            let model_ok = model_part.len() >= 2
                && model_part.as_bytes()[0].is_ascii_alphabetic()
                && model_part.bytes().any(|b| b.is_ascii_digit())
                && model_part.bytes().all(|b| b.is_ascii_alphanumeric());
            let fw_ok = fw_part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
            if model_ok && fw_ok {
                // 固件段统一小写 v 前缀（v126），其余原样
                let firmware = format!("v{}", &fw_part[1..]);
                return (Some(model_part.to_string()), Some(firmware));
            }
        }
    }
    (None, Some(raw.to_string()))
}

/// PLMN -> 运营商名（AI 文档 stat 常见代码表摘要；无映射 None，
/// 调用方 operator 留空但 plmn 照常落库/展示）。
pub fn operator_for_plmn(plmn: &str) -> Option<&'static str> {
    match plmn.trim() {
        "46000" | "46002" | "46007" => Some("中国移动"),
        "46001" | "46006" | "46009" => Some("中国联通"),
        "46003" | "46005" | "46011" => Some("中国电信"),
        _ => None,
    }
}

/// 卡槽原始状态归一：大写去空白；只接受字母数字（防把号码/文案
/// 误当状态），未知值原样大写保留，API 层映射为 unknown。
pub fn normalize_slot_status(raw: &str) -> Option<String> {
    let v = raw.trim().to_ascii_uppercase();
    if v.is_empty() || v.len() > 16 || !v.bytes().all(|b| b.is_ascii_alphanumeric()) {
        None
    } else {
        Some(v)
    }
}

/// 号码可用性判定（复核 05）：输入卡槽原始状态 + 设备在线派生。
/// 返回 (sim_status, available)：
/// - NOSIM -> ("nosim", false)：无卡，历史号码保留但移出发送候选；
/// - POWOFF（卡槽关机）或设备离线 -> ("offline", false)
///   （NOSIM 优先于设备离线，保留更具体的无卡信息）；
/// - NS -> ("noservice", false)，PIN -> ("pin", false)，
///   LT -> ("limited", false)；
/// - OK 且在线 -> ("ok", true)；
/// - 无状态信息且在线 -> ("unknown", true)：存量设备从未取到
///   卡槽状态时不误杀既有发送候选，状态取到后即按上表收紧。
pub fn sim_availability(slot_status: &str, device_online: bool) -> (&'static str, bool) {
    match slot_status.trim().to_ascii_uppercase().as_str() {
        "NOSIM" => ("nosim", false),
        "POWOFF" => ("offline", false),
        "NS" => ("noservice", false),
        "PIN" => ("pin", false),
        "LT" => ("limited", false),
        "OK" => {
            if device_online {
                ("ok", true)
            } else {
                ("offline", false)
            }
        }
        _ => {
            if device_online {
                ("unknown", true)
            } else {
                ("offline", false)
            }
        }
    }
}

/// SSID URL 解码（stat wifi.ssid 为 URL 编码格式，AI 文档摘要）。
/// %XX 按字节解码后 UTF-8 还原；+ 不转空格（SSID 中的 + 是字面量，
/// 编码方若表示空格应用 %20）；非法 % 序列原样保留。
pub fn decode_ssid(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(b) = u8::from_str_radix(hex, 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 号码字段防御：设备偶把状态词塞进号码/运营商字段时不当号码落库。
fn clean_number(v: Option<String>) -> Option<String> {
    v.filter(|n| {
        !matches!(
            n.trim().to_ascii_uppercase().as_str(),
            "NOSIM" | "POWOFF" | "NS" | "PIN" | "LT" | "OK"
        )
    })
}

/// 防御性解析 stat 返回 -> 可回写字段。字段形态依据 AI 文档 stat
/// 摘要：顶层 hwVer（型号+固件拼接）、wifi{ssid(URL 编码),dbm}、
/// slotInfo{slot1_sta,sim1_dbm,sim1_plmn,sim1_msIsdn,...}；同时
/// 容忍 getHtmlData_index 形态（DEV_VER/SIM1_PHNUM/SIM1_STA/
/// WIFI_NAME/WIFI_DBM）与既有别名。缺失不报错、不清空旧值；
/// 唯 current_wifi/wifi_signal 在 wifi 对象/字段明确出现时
/// Some(空/0) 表示未连接，回写清空（见 db.rs）。
/// NOSIM/POWOFF 时设备不返回卡详情：号码/PLMN 缺失即 None，
/// 历史号码保留，靠 simX_status 标记不可用（复核 05）。
pub fn parse_stat_update(value: &Value) -> StatUpdate {
    let text = |slot: u8, flat: &[&str], nested: &[&str]| {
        sim_field(value, slot, flat, nested).and_then(value_to_nonempty_string)
    };
    let signal = |slot: u8, flat: &[&str], nested: &[&str]| {
        sim_field(value, slot, flat, nested).and_then(value_to_signal)
    };
    let slot_status = |slot: u8| {
        let flat: &[&str] = if slot == 1 {
            &[
                "slot1_sta",
                "sim1_sta",
                "SIM1_STA",
                "sim1_status",
                "slot1_status",
            ]
        } else {
            &[
                "slot2_sta",
                "sim2_sta",
                "SIM2_STA",
                "sim2_status",
                "slot2_status",
            ]
        };
        text(slot, flat, &["sta", "status", "slot_sta"]).and_then(|v| normalize_slot_status(&v))
    };
    let plmn = |slot: u8| {
        let flat: &[&str] = if slot == 1 {
            &["sim1_plmn", "sim1plmn", "SIM1_PLMN", "plmn1"]
        } else {
            &["sim2_plmn", "sim2plmn", "SIM2_PLMN", "plmn2"]
        };
        text(slot, flat, &["plmn"])
            .filter(|v| v.len() >= 5 && v.len() <= 6 && v.bytes().all(|b| b.is_ascii_digit()))
    };
    let sim1_plmn = plmn(1);
    let sim2_plmn = plmn(2);
    let operator = |slot: u8, plmn_v: &Option<String>| {
        let flat: &[&str] = if slot == 1 {
            &["sim1operator", "sim1_operator", "SIM1_OP", "operator1"]
        } else {
            &["sim2operator", "sim2_operator", "SIM2_OP", "operator2"]
        };
        clean_number(text(slot, flat, &["operator", "op"])).or_else(|| {
            plmn_v
                .as_deref()
                .and_then(operator_for_plmn)
                .map(str::to_string)
        })
    };
    // hwVer / DEV_VER / firmware 类字段：先取显式 model，再拆拼接值
    let explicit_model = find_field(
        value,
        &["model", "hwModel", "hw_model", "deviceModel", "DEV_MODEL"],
    )
    .and_then(value_to_nonempty_string);
    let ver_raw = find_field(
        value,
        &[
            "hwVer",
            "hw_ver",
            "firmware_version",
            "firmwareVersion",
            "firmware",
            "DEV_VER",
            "dev_ver",
            "fwVer",
            "fw_version",
            "version",
        ],
    )
    .and_then(value_to_nonempty_string);
    let (split_model, firmware_version) = match &ver_raw {
        Some(raw) => split_hw_ver(raw),
        None => (None, None),
    };
    // 当前 WiFi：wifi 对象优先（ssid 明确出现即 Some，空=未连接），
    // 其次平铺 WIFI_NAME 类字段。
    let (current_wifi, wifi_signal) = {
        let wifi_obj = find_field(value, &["wifi"]).filter(|v| v.is_object());
        let from_obj = wifi_obj.and_then(|w| {
            let ssid = w.get("ssid").and_then(|v| match v {
                Value::String(s) => Some(decode_ssid(s)),
                _ => None,
            })?;
            let dbm = w.get("dbm").and_then(value_to_signal);
            Some((ssid, dbm))
        });
        match from_obj {
            Some((ssid, dbm)) => (Some(ssid), dbm.or(Some(0))),
            None => {
                let flat = find_field(
                    value,
                    &["WIFI_NAME", "wifi_name", "current_wifi", "currentWifi"],
                )
                .and_then(|v| match v {
                    Value::String(s) => Some(decode_ssid(s)),
                    _ => None,
                });
                let dbm = find_field(value, &["WIFI_DBM", "wifi_dbm", "wifi_signal"])
                    .and_then(value_to_signal);
                match flat {
                    Some(ssid) => (Some(ssid), dbm.or(Some(0))),
                    None => (None, dbm),
                }
            }
        }
    };
    StatUpdate {
        sim1number: clean_number(text(
            1,
            &[
                "sim1number",
                "sim1_number",
                "SIM1_PHNUM",
                "sim1phnum",
                "phone1",
                "sim1_msIsdn",
                "sim1_msisdn",
            ],
            &["number", "phnum", "phone", "msIsdn", "msisdn"],
        )),
        sim1operator: operator(1, &sim1_plmn),
        sim1signal: signal(
            1,
            &[
                "sim1signal",
                "sim1_signal",
                "SIM1_SIGNAL",
                "signal1",
                "sim1_dbm",
            ],
            &["signal", "dbm", "rssi"],
        ),
        sim1_status: slot_status(1),
        sim1_plmn,
        sim2number: clean_number(text(
            2,
            &[
                "sim2number",
                "sim2_number",
                "SIM2_PHNUM",
                "sim2phnum",
                "phone2",
                "sim2_msIsdn",
                "sim2_msisdn",
            ],
            &["number", "phnum", "phone", "msIsdn", "msisdn"],
        )),
        sim2operator: operator(2, &sim2_plmn),
        sim2signal: signal(
            2,
            &[
                "sim2signal",
                "sim2_signal",
                "SIM2_SIGNAL",
                "signal2",
                "sim2_dbm",
            ],
            &["signal", "dbm", "rssi"],
        ),
        sim2_status: slot_status(2),
        sim2_plmn,
        model: explicit_model.or(split_model),
        firmware_version,
        current_wifi,
        wifi_signal,
    }
}

/// readcard 返回 -> 指定卡槽的 StatUpdate（平铺 msIsdn/sta/plmn/dbm
/// 类字段；形态未真机验证，防御性多别名，缺失不清空）。
pub fn parse_readcard_update(value: &Value, slot: i64) -> StatUpdate {
    let mut upd = parse_stat_update(value);
    // stat 形态已带槽位字段时直接用；readcard 平铺字段补当前槽
    let number = clean_number(
        find_field(value, &["msIsdn", "msisdn", "number", "phnum", "phone"])
            .and_then(value_to_nonempty_string),
    );
    let status = find_field(value, &["sta", "status", "slot_sta", "sim_sta"])
        .and_then(value_to_nonempty_string)
        .and_then(|v| normalize_slot_status(&v));
    let plmn = find_field(value, &["plmn"])
        .and_then(value_to_nonempty_string)
        .filter(|v| v.len() >= 5 && v.len() <= 6 && v.bytes().all(|b| b.is_ascii_digit()));
    let signal = find_field(value, &["dbm", "signal", "rssi"]).and_then(value_to_signal);
    let operator =
        clean_number(find_field(value, &["operator", "op"]).and_then(value_to_nonempty_string))
            .or_else(|| {
                plmn.as_deref()
                    .and_then(operator_for_plmn)
                    .map(str::to_string)
            });
    if slot == 2 {
        if upd.sim2number.is_none() {
            upd.sim2number = number;
        }
        if upd.sim2_status.is_none() {
            upd.sim2_status = status;
        }
        if upd.sim2_plmn.is_none() {
            upd.sim2_plmn = plmn;
        }
        if upd.sim2signal.is_none() {
            upd.sim2signal = signal;
        }
        if upd.sim2operator.is_none() {
            upd.sim2operator = operator;
        }
    } else {
        if upd.sim1number.is_none() {
            upd.sim1number = number;
        }
        if upd.sim1_status.is_none() {
            upd.sim1_status = status;
        }
        if upd.sim1_plmn.is_none() {
            upd.sim1_plmn = plmn;
        }
        if upd.sim1signal.is_none() {
            upd.sim1signal = signal;
        }
        if upd.sim1operator.is_none() {
            upd.sim1operator = operator;
        }
    }
    upd
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_variants() {
        assert_eq!(base_url("192.168.1.10", 80), "http://192.168.1.10");
        assert_eq!(base_url("192.168.1.10", 0), "http://192.168.1.10");
        assert_eq!(base_url("127.0.0.1", 18080), "http://127.0.0.1:18080");
        assert_eq!(base_url("fd00::1", 80), "http://[fd00::1]");
        assert_eq!(base_url("fd00::1", 8080), "http://[fd00::1]:8080");
        assert_eq!(base_url("[fd00::1]", 80), "http://[fd00::1]");
    }

    #[test]
    fn derived_status_window() {
        let now = 1_000_000;
        assert_eq!(derived_status(now, now), "online");
        assert_eq!(derived_status(now - ONLINE_WINDOW_SECS, now), "online");
        assert_eq!(derived_status(now - ONLINE_WINDOW_SECS - 1, now), "offline");
        assert_eq!(derived_status(0, now), "offline");
        assert_eq!(derived_status(now + 60, now), "online");
    }

    #[test]
    fn redact_url_and_json() {
        assert_eq!(
            redact_sensitive_text("GET http://x/cb?token=abc123&ok=1 HTTP/1.1"),
            "GET http://x/cb?token=***&ok=1 HTTP/1.1"
        );
        assert_eq!(
            redact_sensitive_text("http://x/?password=hunter2&key=k1&sign=s1"),
            "http://x/?password=***&key=***&sign=***"
        );
        assert_eq!(
            redact_sensitive_text(r#"{"token":"abc","n":1}"#),
            r#"{"token":"***","n":1}"#
        );
        assert_eq!(
            redact_sensitive_text("Authorization: Bearer abc.def"),
            "Authorization: Bearer ***"
        );
        // 非敏感参数与空值不动；词内子串不误伤
        assert_eq!(
            redact_sensitive_text("monkey=banana&token=&a=1"),
            "monkey=banana&token=&a=1"
        );
        assert_eq!(redact_sensitive_text("普通日志一行"), "普通日志一行");
        assert_eq!(
            redact_sensitive_text("https://fixture.invalid/?%74oken=fixture-secret&api%5fkey=secret2&normal=value"),
            "https://fixture.invalid/?%74oken=***&api%5fkey=***&normal=value"
        );
        assert_eq!(
            redact_sensitive_text("wps=wifi-secret&signKey1=sign-secret&WDF_SIGN_KEY2=another&BARK_DEVICE_KEY0=key"),
            "wps=***&signKey1=***&WDF_SIGN_KEY2=***&BARK_DEVICE_KEY0=***"
        );
    }

    #[test]
    fn redact_value_and_mask_card() {
        let v = json!({"ssid":"home","pwd":"secret1","url":"http://x/?token=t1"});
        let r = redact_value(&v);
        assert_eq!(r["pwd"], "***");
        assert_eq!(r["url"], "http://x/?token=***");
        assert_eq!(r["ssid"], "home");

        assert_eq!(mask_identifier("8986001234567890123"), "****0123");
        assert_eq!(mask_identifier("123"), "****");
        let card = mask_card_value(
            &json!({"iccid":"8986001234567890123","imsi":"460001234567890","slot":1}),
        );
        assert_eq!(card["iccid"], "****0123");
        assert_eq!(card["imsi"], "****7890");
        assert_eq!(card["slot"], 1);
    }

    #[test]
    fn ctrl_error_mapping() {
        let cases: Vec<(CtrlError, u16)> = vec![
            (CtrlError::AuthFailed("x".into()), 502),
            (
                CtrlError::BusinessFailed {
                    code: Some(3),
                    detail: "no".into(),
                },
                502,
            ),
            (CtrlError::UnknownOutcome("x".into()), 502),
            (CtrlError::Timeout, 504),
            (CtrlError::Connect("x".into()), 502),
            (
                CtrlError::Http {
                    status: 500,
                    detail: "x".into(),
                },
                502,
            ),
            (CtrlError::Malformed("x".into()), 502),
            (
                CtrlError::Blocked("设备 IP 不在允许的内网范围内".into()),
                400,
            ),
            (CtrlError::ConfirmRequired, 400),
        ];
        for (err, want) in cases {
            let api = ctrl_error_to_api(err);
            assert_eq!(api.status.as_u16(), want);
            assert!(!api.detail.is_empty());
        }
        // 业务 detail 中的凭据不回显
        let api = ctrl_error_to_api(CtrlError::BusinessFailed {
            code: Some(1),
            detail: "url http://d/ctrl?token=mock-token failed".into(),
        });
        assert!(!api.detail.contains("mock-token"), "{}", api.detail);
    }

    #[test]
    fn parse_stat_defensive() {
        let u = parse_stat_update(&json!({
            "SIM1_PHNUM": "13800000000", "SIM1_SIGNAL": "-70dBm",
            "sims": {"sim2": {"number": "13900000000", "operator": "CMCC", "signal": -81}},
            "DEV_VER": "1.2.3"
        }));
        assert_eq!(u.sim1number.as_deref(), Some("13800000000"));
        assert_eq!(u.sim1signal, Some(-70));
        assert_eq!(u.sim2number.as_deref(), Some("13900000000"));
        assert_eq!(u.sim2signal, Some(-81));
        assert_eq!(u.firmware_version.as_deref(), Some("1.2.3"));
        // 缺失/空/类型不对 -> None，不清空
        let u2 = parse_stat_update(&json!({"sim1number": "", "sim1signal": {"x": 1}}));
        assert_eq!(u2, StatUpdate::default());
        assert_eq!(parse_stat_update(&json!("garbage")), StatUpdate::default());
    }

    #[test]
    fn api_json_has_no_credentials() {
        let rec = DeviceRecord {
            id: 7,
            instance_id: "inst-test".into(),
            dev_id: "d1".into(),
            grp: "".into(),
            ip: "192.168.1.10".into(),
            port: 80,
            mac: "aa:bb".into(),
            user: "admin".into(),
            passwd: "mock-pass".into(),
            status_stored: "online".into(),
            last_seen: 0,
            sim1number: "".into(),
            sim1operator: "CMCC".into(),
            sim1signal: 70,
            sim1_status: "OK".into(),
            sim1_plmn: "46000".into(),
            sim2number: "".into(),
            sim2operator: "".into(),
            sim2signal: 0,
            sim2_status: "NOSIM".into(),
            sim2_plmn: "".into(),
            token: "mock-token".into(),
            model: "X31".into(),
            firmware_version: "v126".into(),
            current_wifi: "mockwifi".into(),
            wifi_signal: 80,
            alias: "a".into(),
            created: "2026-12-14 00:00:00".into(),
            last_seen_source: "heartbeat".into(),
            last_heartbeat_ts: 999_000,
            identity_unconfirmed: true,
        };
        let v = rec.to_api_json(1_000_000);
        let s = v.to_string();
        assert!(!s.contains("mock-pass") && !s.contains("mock-token"), "{s}");
        assert_eq!(v["status"], "offline"); // lastSeen=0 派生离线，不信存量 status
        assert_eq!(v["grp"], "auto");
        assert_eq!(v["lastSeenSource"], "heartbeat");
        assert_eq!(v["lastHeartbeatTs"], 999_000);
        assert_eq!(v["sims"]["sim1"]["label"], "CMCC");
        assert_eq!(v["sims"]["sim2"]["label"], "SIM");
        let dbg = format!("{rec:?}");
        assert!(
            !dbg.contains("mock-pass") && !dbg.contains("mock-token"),
            "{dbg}"
        );
    }
}
