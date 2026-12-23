//! 阶段1 A路：假设备 mock（测试替身，非真机行为证明）。
//!
//! 应答形态依据 AI 文档 Top5 命令文件 + docs/device-protocol.md §5；
//! 文档不明处在代码注释标「mock 假设」，全部未真机验证。
//! token 错误形态按 AI 文档：HTTP 200 + {"type":401,"code":100,"note":"Invalid token."}。
//!
//! 阶段2 B路扩展（短信/拨号/WiFi下发/SIM/OTA）：设备端点形态依据原版
//! device_client.py / routes/devices.py 实际调用（GET /mgr?a=sendsms、
//! GET /ap?a=apadd、POST /mgr?a=updatePhnum、GET /ota?a=chkNewVer|updOtaOnline、
//! POST /mgr?a=getHtmlData_index），ctrl sendsms 参数依据 AI 文档
//! 《控制命令/短信命令/sendsms - 外发短信.md》摘要（p1=卡槽 p2=号码 p3=内容）。
//! 成功应答体形态（{success:true} 等）为静态推断、待真机：原版对 apadd/
//! updatePhnum/updOtaOnline 只看 HTTP 200、不读体，chkNewVer 只假设
//! curVer/newVer/hasUpdate 字段。请求录制对 token/pwd/content/phone 与
//! ctrl p2/p3/p4（号码/短信/TTS）一律打码，不落原文。
use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Json, Response},
    routing::{get, post},
    Router,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::ctrl::{parse_auth_params, pct_decode, redact};

#[derive(Clone, Debug)]
pub struct MockConfig {
    pub user: String,
    pub password: String,
    pub token: String,
    pub realm: String,
    /// 每请求人工延迟（测超时分类）
    pub delay_ms: u64,
    /// passwdMgr 返回 TOKEN 是否 HTML 包裹（测剥标签；真实形态待真机 §6-V6）
    pub token_html_wrap: bool,
    /// Digest challenge algorithm（"MD5" / "MD5-sess" / "SHA-256"）
    pub algorithm: String,
    /// Digest challenge qop；None = 不发 qop（RFC2069 形态）
    pub qop: Option<String>,
    pub opaque: Option<String>,
}
impl Default for MockConfig {
    fn default() -> Self {
        Self {
            user: "admin".into(),
            password: "mock-pass".into(),
            token: "mock-token".into(),
            realm: "asyncesp".into(),
            delay_ms: 0,
            token_html_wrap: false,
            algorithm: "MD5".into(),
            qop: Some("auth".into()),
            opaque: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    /// 原始 query，但 token 值已打码（保留 cmd 与 p* 供断言）
    pub query: String,
}

#[derive(Clone)]
pub struct MockHandle {
    /// Hardware-reported identity, independently mutable to simulate DHCP replacement.
    pub reported_dev_id: Arc<Mutex<Option<String>>>,
    pub requests: Arc<Mutex<Vec<RecordedRequest>>>,
    /// 注入下一次指定 cmd 的业务失败（code=200）；"*" 匹配任意 cmd。消费后清空。
    pub fail_next_cmd: Arc<Mutex<Option<String>>>,
    /// 当前有效 token（rotate_token 改它，模拟设备改密/token 轮换）
    pub current_token: Arc<Mutex<String>>,
    /// 已保存 WiFi (ssid, pwd 原文)；askwfstore 输出时按文档规则脱敏
    pub wifi_store: Arc<Mutex<Vec<(String, String)>>>,
    /// 已执行 cmd 记录（含 delwf/restart/slotrst 等状态改变型命令）
    pub executed: Arc<Mutex<Vec<String>>>,
    pub delay_ms: Arc<Mutex<u64>>,
    // ---- 阶段2 B路扩展（只增，默认值保持既有测试兼容）----
    /// 已发送短信记录（脱敏：slot/号码尾4/内容长度，不存内容原文）
    pub sms_sent: Arc<Mutex<Vec<String>>>,
    /// 已拨号记录（脱敏：slot/号码尾4/duration/tts长度）
    pub dial_log: Arc<Mutex<Vec<String>>>,
    /// SIM 号码状态 (sim1, sim2)：updatePhnum 写、getHtmlData_index 读
    pub sim_numbers: Arc<Mutex<(String, String)>>,
    /// OTA 版本状态 (curVer, newVer, hasUpdate)：chkNewVer 读、updOtaOnline 推进
    pub ota_versions: Arc<Mutex<(String, String, bool)>>,
    /// 当前 WiFi 名：apadd 写、getHtmlData_index 的 WIFI_NAME 读
    pub current_wifi: Arc<Mutex<String>>,
    /// v5.1.1：卡槽原始状态 (sim1, sim2)，stat slotInfo.slotX_sta 与
    /// getHtmlData_index SIMX_STA 读；默认 ("OK","OK")，可注入
    /// NOSIM/POWOFF/NS/PIN/LT 测无卡标记（mock 假设形态）。
    pub sim_status: Arc<Mutex<(String, String)>>,
    /// 注入下一次指定设备端点业务失败（sendsms/apadd/updatePhnum/
    /// chkNewVer/updOtaOnline/getHtmlData_index）。消费后清空。
    pub fail_next_endpoint: Arc<Mutex<Option<String>>>,
    /// 注入下一次指定端点延迟毫秒（Digest 通过后、执行前延迟，
    /// 模拟 OTA 重启超时等）。消费后清空。
    pub delay_next_endpoint: Arc<Mutex<Option<(String, u64)>>>,
    // ---- 阶段2集成（C路端点合并）：PROPF 配置 / 转发配置 ----
    /// 当前 PROPF 配置全文：getHtmlData_propfMgr 读、updateProf 写。
    /// 初始样本含 wps/uip 主 JSON + 分隔符 + 模板段（mock 假设形态）。
    pub config_text: Arc<Mutex<String>>,
    /// 最近一次 saveForwardConfig 的 form（敏感值打码后存，供断言）。
    pub forward_config: Arc<Mutex<Vec<(String, String)>>>,
    /// 武装后：下一次 updateProf 之后的首次 PROPF 回读返回污染内容
    /// （测配置写后回读不一致自动回滚），消费后自动解除。
    pub pollute_config_readback: Arc<Mutex<bool>>,
    // ---- v5.1.1 B路注入（只增，默认空保持既有测试兼容）----
    /// 下一次指定 cmd 的完整 ctrl 应答体注入（消费后清空）：
    /// 测 401 受理 / 402 成功 / 402 失败 / 无 type 等形态。
    pub next_ctrl_response: Arc<Mutex<Option<(String, Value)>>>,
    /// 下一次 saveForwardConfig 的 (HTTP 状态, 原始响应体) 注入（消费后清空）：
    /// 测空体/HTML/空对象/业务失败/明确成功等转发形态。
    pub next_forward_response: Arc<Mutex<Option<(u16, String)>>>,
    /// 武装后：下一次 getHtmlData_index 省略 SIM1_PHNUM/SIM2_PHNUM 字段
    /// （测 SIM 清空回读字段缺失不得验证通过），消费后自动解除。
    pub omit_sim_fields_next: Arc<Mutex<bool>>,
    // ---- v5.2.1 B路注入（只增，默认空保持既有测试兼容）----
    /// askwfstore 的 val 形态覆盖（持续生效直到清除）：测形态
    /// 不明（空串/null/未知对象）与空列表时删除不得报 verified。
    pub wifi_store_val_override: Arc<Mutex<Option<Value>>>,
}
impl Default for MockHandle {
    fn default() -> Self {
        Self {
            reported_dev_id: Arc::new(Mutex::new(Some("mockdev00001".into()))),
            requests: Arc::new(Mutex::new(Vec::new())),
            fail_next_cmd: Arc::new(Mutex::new(None)),
            current_token: Arc::new(Mutex::new("mock-token".into())),
            wifi_store: Arc::new(Mutex::new(vec![("mockwifi".into(), "mockpass123".into())])),
            executed: Arc::new(Mutex::new(Vec::new())),
            delay_ms: Arc::new(Mutex::new(0)),
            sms_sent: Arc::new(Mutex::new(Vec::new())),
            dial_log: Arc::new(Mutex::new(Vec::new())),
            sim_numbers: Arc::new(Mutex::new(("13800000001".into(), "13800000002".into()))),
            ota_versions: Arc::new(Mutex::new(("1.0.0".into(), "1.1.0".into(), true))),
            current_wifi: Arc::new(Mutex::new("mockwifi".into())),
            sim_status: Arc::new(Mutex::new(("OK".into(), "OK".into()))),
            fail_next_endpoint: Arc::new(Mutex::new(None)),
            delay_next_endpoint: Arc::new(Mutex::new(None)),
            config_text: Arc::new(Mutex::new(
                "{\"wps\":\"wifi-secret-123\",\"uip\":\"192.168.1.1\",\"name\":\"dev1\",\"smtpPassword\":\"smtp-secret-456\"}\n~~--==~~--==\nold-template"
                    .into(),
            )),
            forward_config: Arc::new(Mutex::new(Vec::new())),
            pollute_config_readback: Arc::new(Mutex::new(false)),
            next_ctrl_response: Arc::new(Mutex::new(None)),
            next_forward_response: Arc::new(Mutex::new(None)),
            omit_sim_fields_next: Arc::new(Mutex::new(false)),
            wifi_store_val_override: Arc::new(Mutex::new(None)),
        }
    }
}
impl MockHandle {
    pub fn set_reported_dev_id(&self, id: Option<&str>) {
        *self.reported_dev_id.lock().unwrap() = id.map(str::to_owned);
    }
    pub fn rotate_token(&self, new_token: &str) {
        *self.current_token.lock().unwrap() = new_token.to_string();
    }
    pub fn set_delay_ms(&self, ms: u64) {
        *self.delay_ms.lock().unwrap() = ms;
    }
    pub fn requests_snapshot(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
    /// 阶段2：注入下一次指定端点业务失败（见 fail_next_endpoint）。
    pub fn fail_next_endpoint(&self, endpoint: &str) {
        *self.fail_next_endpoint.lock().unwrap() = Some(endpoint.to_string());
    }
    /// 阶段2：注入下一次指定端点延迟（Digest 通过后延迟，测超时语义）。
    pub fn delay_next_endpoint(&self, endpoint: &str, ms: u64) {
        *self.delay_next_endpoint.lock().unwrap() = Some((endpoint.to_string(), ms));
    }
    /// 阶段2：设置 OTA 当前/可用版本（hasUpdate 由两者是否相等派生）。
    pub fn set_ota_versions(&self, cur: &str, new: &str) {
        *self.ota_versions.lock().unwrap() = (
            cur.to_string(),
            new.to_string(),
            !new.is_empty() && new != cur,
        );
    }
    pub fn set_ota_metadata(&self, cur: &str, new: &str, has_update: bool) {
        *self.ota_versions.lock().unwrap() = (cur.to_owned(), new.to_owned(), has_update);
    }
    /// 阶段2集成：武装配置回读污染（见 pollute_config_readback）。
    pub fn pollute_next_config_readback(&self) {
        *self.pollute_config_readback.lock().unwrap() = true;
    }
    /// v5.1.1：注入下一次指定 cmd 的完整 ctrl 应答体（原样返回，消费一次）。
    pub fn set_next_ctrl_response(&self, cmd: &str, resp: Value) {
        *self.next_ctrl_response.lock().unwrap() = Some((cmd.to_string(), resp));
    }
    /// v5.1.1：注入通话类应答（teldial/telhangup）：type=401 受理、
    /// 402+code0 完成、402+code!=0 失败。subType 沿用 mock 既有值
    /// （teldial=0、telhangup=24，其余 0）。
    pub fn inject_call_response(&self, cmd: &str, device_type: i64, code: i64) {
        let sub_type = if cmd == "telhangup" { 24 } else { 0 };
        self.set_next_ctrl_response(
            cmd,
            json!({
                "type": device_type, "subType": sub_type, "code": code,
                "val": "", "note": format!("mock injected {cmd} type={device_type} code={code}"),
                "devId": self.reported_dev_id.lock().unwrap().clone(), "netCh": 0, "msgTs": now_ts()
            }),
        );
    }
    /// v5.1.1：注入下一次 saveForwardConfig 原始应答（状态+体，消费一次）。
    pub fn set_next_forward_response(&self, status: u16, body: &str) {
        *self.next_forward_response.lock().unwrap() = Some((status, body.to_string()));
    }
    /// v5.1.1：下一次 getHtmlData_index 省略 SIM 号码字段（消费一次）。
    /// v5.2.1：覆盖 askwfstore 的 val 形态（None 清除恢复正常列表）。
    pub fn set_wifi_store_val_override(&self, val: Option<Value>) {
        *self.wifi_store_val_override.lock().unwrap() = val;
    }
    pub fn omit_sim_fields_next_readback(&self) {
        *self.omit_sim_fields_next.lock().unwrap() = true;
    }
    /// v5.1.1：注入卡槽状态（slot 1|2，sta 如 NOSIM/POWOFF/OK）。
    pub fn set_sim_status(&self, slot: i64, sta: &str) {
        let mut v = self.sim_status.lock().unwrap();
        if slot == 2 {
            v.1 = sta.to_string();
        } else {
            v.0 = sta.to_string();
        }
    }
    pub fn sms_count(&self) -> usize {
        self.sms_sent.lock().unwrap().len()
    }
}

#[derive(Clone)]
struct MockState {
    cfg: MockConfig,
    handle: MockHandle,
    nonce: String,
}

/// 绑 127.0.0.1:0 随机端口，返回地址与 handle。
pub async fn spawn_mock(cfg: MockConfig) -> (SocketAddr, MockHandle) {
    spawn_mock_on(cfg, "127.0.0.1:0".parse().unwrap()).await
}

/// 绑指定地址（mock-device binary 用；测试请用 spawn_mock）。
pub async fn spawn_mock_on(cfg: MockConfig, addr: SocketAddr) -> (SocketAddr, MockHandle) {
    let handle = MockHandle {
        current_token: Arc::new(Mutex::new(cfg.token.clone())),
        delay_ms: Arc::new(Mutex::new(cfg.delay_ms)),
        ..MockHandle::default()
    };
    let state = MockState {
        cfg,
        handle: handle.clone(),
        nonce: "mocknonce0123456789".into(),
    };
    let app = Router::new()
        .route("/mgr", get(mgr_get).post(mgr_post))
        .route("/ctrl", get(ctrl_get))
        // 阶段2 B路：WiFi 下发 / OTA（原版实际端点，Digest）
        .route("/ap", get(ap_get))
        .route("/ota", get(ota_get))
        // 阶段2集成（C路）：转发配置下发（原版 saveForwardConfig，Digest）
        .route("/saveForwardConfig", post(save_forward_config))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("mock bind 失败");
    let local = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (local, handle)
}

fn now_ts() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

async fn maybe_delay(st: &MockState) {
    let ms = *st.handle.delay_ms.lock().unwrap();
    if ms > 0 {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
}

/// 请求录制脱敏：ctrl::redact 覆盖 token/pwd/password 等；阶段2 再打码
/// 短信 content、号码 phone 与 ctrl p2/p3/p4（号码/短信内容/TTS 文本），
/// 录制中不留原文（保留键名与 cmd/a 供断言）。
fn redact_recorded_query(raw: &str) -> String {
    let redacted = redact(raw);
    redacted
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((k, _))
                if matches!(
                    k.to_ascii_lowercase().as_str(),
                    "content" | "phone" | "p2" | "p3" | "p4"
                ) =>
            {
                format!("{k}=***")
            }
            _ => pair.to_string(),
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn record(st: &MockState, method: &str, path: &str, raw_query: &str) {
    st.handle.requests.lock().unwrap().push(RecordedRequest {
        method: method.into(),
        path: path.into(),
        query: redact_recorded_query(raw_query),
    });
}

/// 阶段2 失败/延迟注入：命中指定端点时消费注入。
/// 返回 true 表示应回业务失败。延迟在 Digest 通过后、执行前生效，
/// 模拟「请求已达设备但应答超时」（如 OTA 重启）。
async fn endpoint_fault(st: &MockState, endpoint: &str) -> bool {
    let delay = {
        let mut slot = st.handle.delay_next_endpoint.lock().unwrap();
        match slot.as_ref() {
            Some((ep, ms)) if ep == endpoint => {
                let ms = *ms;
                *slot = None;
                Some(ms)
            }
            _ => None,
        }
    };
    if let Some(ms) = delay {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
    let mut fail = st.handle.fail_next_endpoint.lock().unwrap();
    if fail.as_deref() == Some(endpoint) {
        *fail = None;
        st.handle
            .executed
            .lock()
            .unwrap()
            .push(format!("{endpoint}(injected-fail)"));
        true
    } else {
        false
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

fn challenge(st: &MockState) -> Response {
    let mut v = format!(
        "Digest realm=\"{}\", nonce=\"{}\", algorithm={}",
        st.cfg.realm, st.nonce, st.cfg.algorithm
    );
    if let Some(qop) = &st.cfg.qop {
        v.push_str(&format!(", qop=\"{qop}\""));
    }
    if let Some(opaque) = &st.cfg.opaque {
        v.push_str(&format!(", opaque=\"{opaque}\""));
    }
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, v)],
        "unauthorized",
    )
        .into_response()
}

fn hash_hex(algorithm: &str, data: &str) -> Option<String> {
    use sha2::Digest as _;
    let d: Vec<u8> = match algorithm {
        "MD5" | "MD5-sess" => <md5::Md5 as md5::Digest>::digest(data.as_bytes()).to_vec(),
        "SHA-256" | "SHA-256-sess" => sha2::Sha256::digest(data.as_bytes()).to_vec(),
        "SHA-512-256" | "SHA-512-256-sess" => sha2::Sha512_256::digest(data.as_bytes()).to_vec(),
        _ => return None,
    };
    Some(d.iter().map(|b| format!("{b:02x}")).collect())
}

/// 服务端 Digest 校验（RFC7616 重算 response 比对）。
fn digest_ok(st: &MockState, headers: &HeaderMap, method: &str, body: &[u8]) -> bool {
    let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Some(rest) = auth.trim().strip_prefix("Digest") else {
        return false;
    };
    let params = parse_auth_params(rest);
    let get = |k: &str| {
        params
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.as_str())
    };
    let (Some(username), Some(realm), Some(nonce), Some(uri), Some(response)) = (
        get("username"),
        get("realm"),
        get("nonce"),
        get("uri"),
        get("response"),
    ) else {
        return false;
    };
    if username != st.cfg.user || realm != st.cfg.realm || nonce != st.nonce {
        return false;
    }
    if let Some(opaque) = &st.cfg.opaque {
        if get("opaque") != Some(opaque.as_str()) {
            return false;
        }
    }
    let algorithm = get("algorithm").unwrap_or("MD5");
    let Some(mut ha1) = hash_hex(
        algorithm,
        &format!("{}:{}:{}", st.cfg.user, st.cfg.realm, st.cfg.password),
    ) else {
        return false;
    };
    if algorithm.to_ascii_lowercase().ends_with("-sess") {
        let Some(cnonce) = get("cnonce") else {
            return false;
        };
        let Some(h) = hash_hex(algorithm, &format!("{ha1}:{nonce}:{cnonce}")) else {
            return false;
        };
        ha1 = h;
    }
    let ha2 = if get("qop") == Some("auth-int") {
        use sha2::Digest as _;
        let d: Vec<u8> = match algorithm {
            "MD5" | "MD5-sess" => <md5::Md5 as md5::Digest>::digest(body).to_vec(),
            "SHA-256" | "SHA-256-sess" => sha2::Sha256::digest(body).to_vec(),
            _ => return false,
        };
        let bh: String = d.iter().map(|b| format!("{b:02x}")).collect();
        hash_hex(algorithm, &format!("{method}:{uri}:{bh}"))
    } else {
        hash_hex(algorithm, &format!("{method}:{uri}"))
    };
    let Some(ha2) = ha2 else { return false };
    let expected = match (get("qop"), get("nc"), get("cnonce")) {
        (Some(qop), Some(nc), Some(cnonce)) => hash_hex(
            algorithm,
            &format!("{ha1}:{nonce}:{nc}:{cnonce}:{qop}:{ha2}"),
        ),
        _ => hash_hex(algorithm, &format!("{ha1}:{nonce}:{ha2}")),
    };
    expected.as_deref() == Some(response)
}

async fn mgr_get(
    State(st): State<MockState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Response {
    record(&st, "GET", "/mgr", uri.query().unwrap_or(""));
    maybe_delay(&st).await;
    if !digest_ok(&st, &headers, "GET", b"") {
        return challenge(&st);
    }
    let q = parse_query(uri.query().unwrap_or(""));
    match q.get("a").map(|s| s.as_str()) {
        // 阶段2：原版短信端点 GET /mgr?a=sendsms&sid=&phone=&content=
        // （Digest；成功判定原版要求 JSON success===true，此形态为代码事实，
        // 失败体字段为静态推断待真机）。未认证请求在上方已 401，不执行。
        Some("sendsms") => {
            if endpoint_fault(&st, "sendsms").await {
                return Json(json!({"success": false, "note": "mock injected failure"}))
                    .into_response();
            }
            let sid = q.get("sid").cloned().unwrap_or_default();
            let phone = q.get("phone").cloned().unwrap_or_default();
            let content = q.get("content").cloned().unwrap_or_default();
            if !matches!(sid.as_str(), "1" | "2") || phone.is_empty() || content.trim().is_empty() {
                return Json(json!({"success": false, "note": "invalid sms params"}))
                    .into_response();
            }
            st.handle.executed.lock().unwrap().push("sendsms".into());
            st.handle.sms_sent.lock().unwrap().push(format!(
                "slot={sid} phone={} len={}",
                mask_phone(&phone),
                content.chars().count()
            ));
            if endpoint_fault(&st, "sendsms-after-dispatch-503").await {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            Json(json!({"success": true})).into_response()
        }
        // 无 a：D1 探测（既有行为不变）
        _ => (StatusCode::OK, "mock device").into_response(),
    }
}

/// 阶段2：GET /ap?a=apadd&ssid=&pwd=（原版 WiFi 下发，Digest，只看 200；
/// 应答体 {success:true} 为静态推断待真机）。写 wifi_store + current_wifi，
/// 供 askwfstore / getHtmlData_index 回读验证。
async fn ap_get(State(st): State<MockState>, headers: HeaderMap, uri: axum::http::Uri) -> Response {
    record(&st, "GET", "/ap", uri.query().unwrap_or(""));
    maybe_delay(&st).await;
    if !digest_ok(&st, &headers, "GET", b"") {
        return challenge(&st);
    }
    let q = parse_query(uri.query().unwrap_or(""));
    if q.get("a").map(|s| s.as_str()) != Some("apadd") {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"success": false, "note": "unknown a"})),
        )
            .into_response();
    }
    if endpoint_fault(&st, "apadd-empty-200").await {
        return StatusCode::OK.into_response();
    }
    if endpoint_fault(&st, "apadd").await {
        return Json(json!({"success": false, "note": "mock injected failure"})).into_response();
    }
    let ssid = q.get("ssid").cloned().unwrap_or_default();
    let pwd = q.get("pwd").cloned().unwrap_or_default();
    if ssid.is_empty() {
        return Json(json!({"success": false, "note": "ssid required"})).into_response();
    }
    {
        let mut store = st.handle.wifi_store.lock().unwrap();
        store.retain(|(s, _)| !s.eq_ignore_ascii_case(&ssid));
        store.push((ssid.clone(), pwd));
    }
    *st.handle.current_wifi.lock().unwrap() = ssid;
    st.handle.executed.lock().unwrap().push("apadd".into());
    Json(json!({"success": true})).into_response()
}

/// 阶段2：GET /ota?a=chkNewVer|updOtaOnline（原版 OTA，Digest；
/// chkNewVer 字段 curVer/newVer/hasUpdate 为原版代码假设，updOtaOnline
/// 应答体原版不读、{success:true} 为静态推断待真机）。
/// upd 成功即把 curVer 推进到 newVer（真实升级含重启窗口，靠
/// delay_next_endpoint 注入模拟超时/pending）。
async fn ota_get(
    State(st): State<MockState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Response {
    record(&st, "GET", "/ota", uri.query().unwrap_or(""));
    maybe_delay(&st).await;
    if !digest_ok(&st, &headers, "GET", b"") {
        return challenge(&st);
    }
    let q = parse_query(uri.query().unwrap_or(""));
    match q.get("a").map(|s| s.as_str()) {
        Some("chkNewVer") => {
            if endpoint_fault(&st, "chkNewVer").await {
                return Json(json!({"success": false, "note": "mock injected failure"}))
                    .into_response();
            }
            let (cur, new, has) = st.handle.ota_versions.lock().unwrap().clone();
            if endpoint_fault(&st, "chkNewVer-no-flag").await {
                return Json(json!({"curVer": cur, "newVer": new})).into_response();
            }
            Json(json!({"curVer": cur, "newVer": new, "hasUpdate": has})).into_response()
        }
        Some("updOtaOnline") => {
            if endpoint_fault(&st, "updOtaOnline-http-503").await {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            if endpoint_fault(&st, "updOtaOnline").await {
                return Json(json!({"success": false, "note": "mock injected failure"}))
                    .into_response();
            }
            let mut v = st.handle.ota_versions.lock().unwrap();
            if !v.1.is_empty() && v.1 != v.0 {
                v.0 = v.1.clone();
                v.2 = false;
            }
            let cur = v.0.clone();
            drop(v);
            st.handle
                .executed
                .lock()
                .unwrap()
                .push("updOtaOnline".into());
            Json(json!({"success": true, "curVer": cur})).into_response()
        }
        _ => (
            StatusCode::NOT_FOUND,
            Json(json!({"success": false, "note": "unknown a"})),
        )
            .into_response(),
    }
}

async fn mgr_post(
    State(st): State<MockState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: axum::body::Bytes,
) -> Response {
    record(&st, "POST", "/mgr", uri.query().unwrap_or(""));
    maybe_delay(&st).await;
    if !digest_ok(&st, &headers, "POST", &body) {
        return challenge(&st);
    }
    let q = parse_query(uri.query().unwrap_or(""));
    match q.get("a").map(|s| s.as_str()) {
        // 阶段2：POST /mgr?a=getHtmlData_index（原版 D2，E1 keys body；
        // 返回 {success:true,data:{...}} 为原版代码假设，字段值 mock 假值）。
        // 供 WiFi preview 当前 SSID、SIM 写后回读。
        Some("getHtmlData_index") => {
            if endpoint_fault(&st, "getHtmlData_index").await {
                return Json(json!({"success": false, "data": {}})).into_response();
            }
            let (sim1, sim2) = st.handle.sim_numbers.lock().unwrap().clone();
            let (cur_ver, _, _) = st.handle.ota_versions.lock().unwrap().clone();
            let wifi = st.handle.current_wifi.lock().unwrap().clone();
            let (sta1, sta2) = st.handle.sim_status.lock().unwrap().clone();
            // v5.1.1 注入：省略 SIM 字段（回读缺字段形态）
            let omit_sim = {
                let mut slot = st.handle.omit_sim_fields_next.lock().unwrap();
                let v = *slot;
                *slot = false;
                v
            };
            let mut data = json!({
                    "DEV_ID": st.handle.reported_dev_id.lock().unwrap().clone(), "DEV_VER": cur_ver,
                    "SIM1_PHNUM": sim1, "SIM2_PHNUM": sim2,
                    "SIM1_OP": "mock-op", "SIM2_OP": "mock-op",
                    "SIM1_STA": sta1, "SIM2_STA": sta2,
                    "SIM1_SIGNAL": "-70", "SIM2_SIGNAL": "-75",
                    "WIFI_NAME": wifi, "WIFI_DBM": "-60"
            });
            if omit_sim {
                if let Some(obj) = data.as_object_mut() {
                    obj.remove("SIM1_PHNUM");
                    obj.remove("SIM2_PHNUM");
                }
            }
            Json(json!({"success": true, "data": data})).into_response()
        }
        // 阶段2：POST /mgr?a=updatePhnum（原版 SIM 写，form
        // sim1Phnum/sim2Phnum，只看 200；{success:true} 静态推断待真机）
        Some("updatePhnum") => {
            if endpoint_fault(&st, "updatePhnum").await {
                return Json(json!({"success": false, "note": "mock injected failure"}))
                    .into_response();
            }
            let form = parse_query(&String::from_utf8_lossy(&body));
            let sim1 = form.get("sim1Phnum").cloned().unwrap_or_default();
            let sim2 = form.get("sim2Phnum").cloned().unwrap_or_default();
            *st.handle.sim_numbers.lock().unwrap() = (sim1, sim2);
            st.handle
                .executed
                .lock()
                .unwrap()
                .push("updatePhnum".into());
            Json(json!({"success": true})).into_response()
        }
        // 阶段2集成（C路）：POST /mgr?a=getHtmlData_propfMgr 读 PROPF
        // （{success:true,data:{PROPF}} 形态为原版代码假设，待真机）。
        Some("getHtmlData_propfMgr") => {
            if endpoint_fault(&st, "getHtmlData_propfMgr").await {
                return Json(json!({"success": false, "data": {}})).into_response();
            }
            let mut cfg = st.handle.config_text.lock().unwrap().clone();
            // 回读污染注入：仅在武装且刚发生过 updateProf 后触发一次
            // （executed 末项为 updateProf 时），模拟设备规范化/写坏。
            let armed = *st.handle.pollute_config_readback.lock().unwrap();
            let last_was_update = st
                .handle
                .executed
                .lock()
                .unwrap()
                .last()
                .map(|e| e == "updateProf")
                .unwrap_or(false);
            if armed && last_was_update {
                *st.handle.pollute_config_readback.lock().unwrap() = false;
                cfg.push_str("\nPOLLUTED-BY-MOCK");
            }
            Json(json!({"success": true, "data": {"PROPF": cfg}})).into_response()
        }
        // 阶段2集成（C路）：POST /mgr?a=updateProf 写 PROPF
        // （form hiddenWifi/hiddenAdminPwd/hiddenUserPwd/propf；
        // {success:true} 静态推断待真机，原版只看 200）。
        Some("updateProf") => {
            if endpoint_fault(&st, "updateProf").await {
                return Json(json!({"success": false, "note": "mock injected failure"}))
                    .into_response();
            }
            let form = parse_query(&String::from_utf8_lossy(&body));
            let propf = form.get("propf").cloned().unwrap_or_default();
            if propf.is_empty() {
                return Json(json!({"success": false, "note": "propf required"})).into_response();
            }
            *st.handle.config_text.lock().unwrap() = propf;
            st.handle.executed.lock().unwrap().push("updateProf".into());
            Json(json!({"success": true})).into_response()
        }
        Some("getHtmlData_passwdMgr") => {
            let tok = st.handle.current_token.lock().unwrap().clone();
            let shown = if st.cfg.token_html_wrap {
                format!("<span>{tok}</span>")
            } else {
                tok
            };
            Json(json!({"success": true, "data": {"TOKEN": shown}})).into_response()
        }
        _ => (
            StatusCode::NOT_FOUND,
            Json(json!({"success": false, "note": "unknown a"})),
        )
            .into_response(),
    }
}

/// 阶段2集成（C路）：POST /saveForwardConfig（Digest，form 含 method
/// 与各 method 字段；{success:true} 静态推断待真机，原版只看 200）。
/// form 整表存状态供断言，敏感键值打码不落原文。
async fn save_forward_config(
    State(st): State<MockState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    record(&st, "POST", "/saveForwardConfig", "");
    maybe_delay(&st).await;
    if !digest_ok(&st, &headers, "POST", &body) {
        return challenge(&st);
    }
    if endpoint_fault(&st, "saveForwardConfig").await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"success": false, "note": "mock injected failure"})),
        )
            .into_response();
    }
    let form = parse_query(&String::from_utf8_lossy(&body));
    let stored: Vec<(String, String)> = form
        .into_iter()
        .map(|(k, v)| {
            let lk = k.to_ascii_lowercase();
            if lk.contains("pwd")
                || lk.contains("pass")
                || lk.contains("token")
                || lk.contains("secret")
                || lk.contains("key")
            {
                (k, "***".to_string())
            } else {
                (k, v)
            }
        })
        .collect();
    *st.handle.forward_config.lock().unwrap() = stored;
    st.handle
        .executed
        .lock()
        .unwrap()
        .push("saveForwardConfig".into());
    // v5.1.1 注入：原始应答形态（空体/HTML/空对象/业务失败等），消费一次。
    // form 已按上方存状态（设备确已收到请求，仅应答形态被替换）。
    let injected = st.handle.next_forward_response.lock().unwrap().take();
    if let Some((status, body)) = injected {
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
        return (status, body).into_response();
    }
    Json(json!({"success": true})).into_response()
}

fn parse_query(raw: &str) -> HashMap<String, String> {
    raw.split('&')
        .filter(|s| !s.is_empty())
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            Some((pct_decode(k), pct_decode(v)))
        })
        .collect()
}

fn mask_pwd(pwd: &str) -> String {
    // AI 文档 askwfstore 脱敏规则：≤4 全显，>4 保前2后2中间打星
    let chars: Vec<char> = pwd.chars().collect();
    if chars.len() <= 4 {
        pwd.to_string()
    } else {
        format!(
            "{}{}{}",
            chars[..2].iter().collect::<String>(),
            "*".repeat(chars.len() - 4),
            chars[chars.len() - 2..].iter().collect::<String>()
        )
    }
}

fn base_resp(sub_type: i64, code: i64, val: Value, note: &str) -> Value {
    json!({
        "subType": sub_type, "code": code, "val": val, "note": note,
        "devId": "mockdev00001", "type": 402, "netCh": 0, "msgTs": now_ts()
    })
}
fn param_err(sub_type: i64, val: &str, note: &str) -> Value {
    json!({
        "subType": sub_type, "code": 101, "val": val, "note": note,
        "devId": "mockdev00001", "type": 401, "netCh": 0, "msgTs": now_ts()
    })
}
fn slot_ok(p: Option<&String>) -> bool {
    matches!(p.map(|s| s.as_str()), Some("1") | Some("2"))
}
fn clamp_delay(p: Option<&String>) -> i64 {
    // restart/slotrst 文档：默认5，非数字用默认，钳制 1..30
    match p.and_then(|s| s.parse::<i64>().ok()) {
        Some(v) => v.clamp(1, 30),
        None => 5,
    }
}

/// stat wifi.ssid 的 URL 编码（mock 假设：非 ASCII/空格/保留字符 %XX）。
fn pct_encode_ssid(ssid: &str) -> String {
    let mut out = String::new();
    for b in ssid.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

async fn ctrl_get(State(st): State<MockState>, uri: axum::http::Uri) -> Response {
    let raw_q = uri.query().unwrap_or("");
    record(&st, "GET", "/ctrl", raw_q);
    maybe_delay(&st).await;
    let q = parse_query(raw_q);
    let cmd = q.get("cmd").cloned().unwrap_or_default();
    let p = |n: u8| q.get(&format!("p{n}"));
    // token 校验在命令执行前（AI 文档）：错误形态仅 type/code/note 三字段
    let token_ok = q
        .get("token")
        .map(|t| t == &*st.handle.current_token.lock().unwrap())
        .unwrap_or(false);
    if !token_ok {
        return Json(json!({"type": 401, "code": 100, "note": "Invalid token."})).into_response();
    }
    // 注入业务失败
    {
        let mut fail = st.handle.fail_next_cmd.lock().unwrap();
        if fail.as_deref() == Some(cmd.as_str()) || fail.as_deref() == Some("*") {
            *fail = None;
            st.handle
                .executed
                .lock()
                .unwrap()
                .push(format!("{cmd}(injected-fail)"));
            return Json(base_resp(0, 200, json!(""), "mock injected failure")).into_response();
        }
    }
    st.handle.executed.lock().unwrap().push(cmd.clone());
    // v5.1.1 注入：下一次指定 cmd 的完整应答体（401 受理/402 成败/无 type 等），消费一次。
    {
        let injected = {
            let mut slot = st.handle.next_ctrl_response.lock().unwrap();
            match slot.as_ref() {
                Some((c, _)) if c == &cmd => slot.take().map(|(_, v)| v),
                _ => None,
            }
        };
        if let Some(resp) = injected {
            return Json(resp).into_response();
        }
    }
    let mut resp: Value = match cmd.as_str() {
        // 原版 teldial：code/val 形态 mock 假设（原版只判 code==0，val 形态无证据）
        // 阶段2：校验 p1/p2 并脱敏记录拨号（号码尾4、tts 只记长度）
        "teldial" => {
            if !slot_ok(p(1)) || p(2).map(|s| s.is_empty()).unwrap_or(true) {
                param_err(0, "", "Missing or invalid p1/p2")
            } else {
                st.handle.dial_log.lock().unwrap().push(format!(
                    "slot={} phone={} duration={} tts_len={}",
                    p(1).unwrap(),
                    mask_phone(p(2).unwrap()),
                    p(3).cloned().unwrap_or_default(),
                    p(4).map(|s| s.chars().count()).unwrap_or(0)
                ));
                base_resp(0, 0, json!(""), "teldial has been processed.")
            }
        }
        // 阶段2：ctrl sendsms（AI 文档《短信命令/sendsms - 外发短信.md》
        // 摘要：p1=卡槽 p2=号码 p3=内容，code=0 成功/200 失败/101 参数错）。
        // 本路短信路由走原版 /mgr?a=sendsms，此 cmd 供 mock 完整性与对照。
        "sendsms" => {
            if !slot_ok(p(1))
                || p(2).map(|s| s.is_empty()).unwrap_or(true)
                || p(3).map(|s| s.trim().is_empty()).unwrap_or(true)
            {
                param_err(16, "", "Missing or invalid p1/p2/p3")
            } else {
                st.handle.sms_sent.lock().unwrap().push(format!(
                    "slot={} phone={} len={}",
                    p(1).unwrap(),
                    mask_phone(p(2).unwrap()),
                    p(3).unwrap().chars().count()
                ));
                base_resp(16, 0, json!(""), "sendsms has been processed.")
            }
        }
        "telhangup" => {
            if slot_ok(p(1)) {
                base_resp(24, 0, json!(""), "telhangup has been processed.")
            } else {
                param_err(
                    24,
                    "",
                    "Missing or invalid p1 (slotId): must be a number (1 or 2)",
                )
            }
        }
        "askwfstore" | "askwifistore" => {
            // v5.2.1：val 形态覆盖注入（形态不明/空列表测试）
            if let Some(val) = st.handle.wifi_store_val_override.lock().unwrap().clone() {
                base_resp(40, 0, val, "wifi store queried (override).")
            } else {
                let store = st.handle.wifi_store.lock().unwrap();
                let arr: Vec<Value> = store
                .iter()
                .map(|(ssid, pwd)| json!({"ssid": ssid.to_ascii_lowercase(), "pwd": mask_pwd(pwd)}))
                .collect();
                // 文档：val 是 JSON 数组字符串（需二次解析）
                base_resp(
                    40,
                    0,
                    json!(Value::Array(arr).to_string()),
                    "wifi store queried.",
                )
            }
        }
        "delwf" | "delwifi" => match p(1) {
            None => param_err(7, "", "Missing p1 (ssid)"),
            Some(ssid) => {
                // mock 假设：删不存在的 ssid 也 code=0（文档只定义 200=配置保存失败）
                st.handle
                    .wifi_store
                    .lock()
                    .unwrap()
                    .retain(|(s, _)| !s.eq_ignore_ascii_case(ssid));
                base_resp(7, 0, json!(ssid), "wifi deleted.")
            }
        },
        "restart" => {
            let d = clamp_delay(p(1));
            // mock 不真重启，仅记录（executed 已记）
            base_resp(
                15,
                0,
                json!(d.to_string()),
                &format!("Reboot after {d} seconds"),
            )
        }
        "slotrst" => {
            if slot_ok(p(1)) {
                let d = clamp_delay(p(2));
                base_resp(19, 0, json!(""), &format!("slot restart after {d} seconds"))
            } else {
                param_err(
                    19,
                    "",
                    "Missing or invalid p1 (slotId): must be a number (1 or 2)",
                )
            }
        }
        // stat：无 val，顶层字段（文档示例形态；数值均为 mock 假设）。
        // v5.1.1：wifi.ssid 取 current_wifi（URL 编码形态）、卡槽状态
        // 取 sim_status 注入值；NOSIM/POWOFF 时按文档不返回该槽卡
        // 详情（dbm/plmn/iccId/imsi/msIsdn 缺失），测历史号码保留。
        "stat" => {
            let (sta1, sta2) = st.handle.sim_status.lock().unwrap().clone();
            let wifi_ssid = pct_encode_ssid(&st.handle.current_wifi.lock().unwrap());
            let mut slot_info = json!({
                "slot1_sta": sta1, "slot2_sta": sta2,
            });
            if !matches!(sta1.as_str(), "NOSIM" | "POWOFF") {
                slot_info["sim1_dbm"] = json!("80");
                slot_info["sim1_plmn"] = json!("46011");
                slot_info["sim1_iccId"] = json!("89860000000000000001");
                slot_info["sim1_imsi"] = json!("460000000000001");
                slot_info["sim1_msIsdn"] = json!("13800000001");
            }
            if !matches!(sta2.as_str(), "NOSIM" | "POWOFF") {
                slot_info["sim2_dbm"] = json!("70");
                slot_info["sim2_plmn"] = json!("46011");
                slot_info["sim2_iccId"] = json!("89860000000000000002");
                slot_info["sim2_imsi"] = json!("460000000000002");
                slot_info["sim2_msIsdn"] = json!("13800000002");
            }
            json!({
                "type": 402, "subType": 46, "code": 0, "devId": "mockdev00001",
                "hwVer": "X31v126", "netCh": 0, "rstHour": 99, "rstDays": 1,
                "pingIntvl": 110, "ackMax": 8000, "msgTs": now_ts(),
                "devTime": "260101000000", "devTz": 8, "uptime": 1, "mem": 90,
                "wifi": {"mode": "ON", "ssid": wifi_ssid, "ip": "127.0.0.1", "dbm": 80, "txMode": 1, "txdbm": 5},
                "simNet": [sta1 == "OK", sta2 == "OK"], "slotNet": ["auto", "auto"],
                "slotInfo": slot_info
            })
        }
        // readcard：无 val，顶层字段（文档示例形态；卡号均为 mock 假值）
        "readcard" => {
            if slot_ok(p(1)) {
                let slot: i64 = p(1).unwrap().parse().unwrap();
                json!({
                    "subType": 39, "code": 0, "type": 402, "netCh": 0, "slot": slot,
                    "msIsdn": format!("1380000000{slot}"),
                    "iccId": format!("8986000000000000000{slot}"),
                    "imsi": format!("46000000000000{slot}"),
                    "scName": "mock", "simNet": true,
                    "trafficTotalMB": 1024, "trafficConsumedKB": 0,
                    "ratioMin": 70, "ratioMax": 85, "ratioRndTarget": 78,
                    "callInCount": 0, "callInMinutes": 0,
                    "callOutCount": 0, "callOutMinutes": 0,
                    "updateTs": now_ts(), "devId": "mockdev00001", "msgTs": now_ts()
                })
            } else {
                param_err(
                    39,
                    "",
                    "Missing or invalid p1 (slotId): must be a number (1 or 2)",
                )
            }
        }
        "ping" => base_resp(13, 0, json!(""), "Ping response."),
        "askreqlog" => base_resp(72, 0, json!("1,1"), "reqLog queried."),
        "askhttplogcnt" => base_resp(
            73,
            0,
            json!("{\"ok\":1,\"err\":1}"),
            "httpLog count queried.",
        ),
        "askhttplog" => match (p(1), p(2)) {
            (None, _) | (_, None) => {
                param_err(74, "", "p1 (ok/err) and p2 (idx) are both required")
            }
            (Some(kind), Some(idx)) => {
                let kind_l = kind.to_ascii_lowercase();
                if kind_l != "ok" && kind_l != "err" {
                    param_err(74, kind, "p1 must be ok or err")
                } else if idx.is_empty() || !idx.bytes().all(|b| b.is_ascii_digit()) {
                    param_err(74, idx, "p2 must be a non-negative integer")
                } else if idx == "0" {
                    // mock 假设：每类各 1 条日志（与 askhttplogcnt 一致）
                    base_resp(
                        74,
                        0,
                        json!(format!(
                            "26-01-01 00:00:00|200|WIFI|POST / JSON|http://example.invalid/upload|p:{{}}|r:{{\"code\":0}}"
                        )),
                        "httpLog queried.",
                    )
                } else {
                    // 文档：越界 code=200 是遍历终止信号，非系统错误
                    base_resp(74, 200, json!(""), "no such log entry")
                }
            }
        },
        // mock 假设：未知 cmd 返回 101 参数错误
        _ => param_err(0, "", "unknown cmd"),
    };
    if let Some(obj) = resp.as_object_mut() {
        match st.handle.reported_dev_id.lock().unwrap().as_ref() {
            Some(id) => { obj.insert("devId".into(), json!(id)); }
            None => { obj.remove("devId"); }
        }
    }
    if let Some(tid) = q.get("tid") {
        resp["tid"] = json!(tid);
    }
    Json(resp).into_response()
}
