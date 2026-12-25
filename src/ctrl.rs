//! 阶段1 A路：通用 /ctrl 客户端 + 自研 Digest + token 缓存。
//!
//! 协议依据：docs/device-protocol.md §1.3/1.5/1.6/5/7.1（原版 teldial/Digest/token 行为），
//! AI 文档《控制命令/安全模型与token机制.md》及 Top5 命令文件仅作新增命令参考。
//! 全部未真机验证：Digest challenge 实际形态（algorithm/qop/nonce/opaque）、
//! token 失效的真实应答形态、TOKEN 的 HTML 包裹形态均待真机抓包校准（§6-V1/V6）。
//! token 失效判定按设备真实契约：HTTP 401，或业务 code=100 且设备 type=401 / note 含 "Invalid token."
//! （任意 code=100 不视为 token 失效，避免误清缓存重放非幂等命令）。
use serde_json::Value;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub struct DeviceTarget {
    pub base_url: String,
    pub user: String,
    pub password: String,
    pub token: Option<String>,
}
#[derive(Clone, Debug)]
pub struct CtrlOutcome {
    pub code: i64,
    /// 约定（B路依赖）：响应 `val` 字段；无 `val` 时为 raw 本体（如 stat/readcard 顶层字段）。
    pub value: Value,
    pub raw: Value,
    /// v5.1.1：设备消息 `type` 原值（401=受理 / 402=执行结果）；缺失或非整数为 None。
    /// 旧调用方忽略本字段即可，编译不破。
    pub device_type: Option<i64>,
    /// v5.1.1：设备消息 `subType` 原值；缺失或非整数为 None。
    pub sub_type: Option<i64>,
    /// v5.1.1：设备 `note` 原文（已脱敏截断）；无 note 为空串。
    pub note: String,
    /// v5.1.1（08 日志末尾）：仅 askhttplog 的 type=402/subType=74/code=200
    /// 遍历终止语义置 true，表示「无记录」而非业务失败；其余命令恒 false。
    /// 此时 code=200、value 为设备 val（通常空串），调用方须先判本字段再判 code。
    pub no_record: bool,
}

/// v5.1.1（03 通话状态语义）：拨号/挂机等命令的执行状态分类。
/// 冻结契约：401+code0=accepted（仅受理，非完成）；402+code0=completed；
/// code!=0=failed；无 type / type 非 401/402 / 无 code = unknown（不得报完成）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallStatus {
    Accepted,
    Completed,
    Failed,
    Unknown,
}
impl CallStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            CallStatus::Accepted => "accepted",
            CallStatus::Completed => "completed",
            CallStatus::Failed => "failed",
            CallStatus::Unknown => "unknown",
        }
    }
}

/// 按设备消息 type/code 分类通话状态（纯函数，契约见 CallStatus）。
pub fn classify_call(device_type: Option<i64>, code: Option<i64>) -> CallStatus {
    match code {
        Some(c) if c != 0 => CallStatus::Failed,
        Some(0) => match device_type {
            Some(401) => CallStatus::Accepted,
            Some(402) => CallStatus::Completed,
            _ => CallStatus::Unknown,
        },
        _ => CallStatus::Unknown,
    }
}

impl CtrlOutcome {
    /// 本次应答的通话状态语义（拨号/挂机用；其他命令亦可参考 type）。
    pub fn call_status(&self) -> CallStatus {
        classify_call(self.device_type, Some(self.code))
    }
}

/// v5.1.1：带设备 type/subType/code/note 的失败结构（`call_typed` 返回）。
/// `call` 仍返回 CtrlError，旧调用方（含 devices.rs 穷尽匹配）编译不破；
/// 拨号/挂机等需透传 type 的调用方改用 `call_typed`。
#[derive(Clone, Debug)]
pub struct CtrlFailure {
    pub error: CtrlError,
    pub device_type: Option<i64>,
    pub sub_type: Option<i64>,
    pub code: Option<i64>,
    pub note: String,
}
/// v5.1.1（07 删除 WiFi 回读核对）：已存 WiFi 列表中是否仍含目标 SSID。
/// 大小写不敏感（设备可能小写化 SSID，mock 同形态，待真机校准）；
/// list 接受 extract_wifi_list 的数组形态（对象含 ssid/name/WIFI_NAME/wifiName，
/// 或字符串项）。删除后回读仍含目标 -> 调用方报未确认，不得报已删除。
pub fn wifi_ssid_present(list: &Value, ssid: &str) -> bool {
    let Some(items) = list.as_array() else {
        return false;
    };
    items.iter().any(|item| match item {
        Value::Object(map) => ["ssid", "name", "WIFI_NAME", "wifiName"].iter().any(|k| {
            map.get(*k)
                .and_then(|v| v.as_str())
                .map(|s| s.eq_ignore_ascii_case(ssid))
                .unwrap_or(false)
        }),
        Value::String(s) => s.eq_ignore_ascii_case(ssid),
        _ => false,
    })
}

impl CtrlFailure {
    fn bare(error: CtrlError) -> Self {
        Self {
            error,
            device_type: None,
            sub_type: None,
            code: None,
            note: String::new(),
        }
    }
    /// 通话状态语义：业务失败（code!=0）为 Failed；传输/形态不明为 Unknown。
    pub fn call_status(&self) -> CallStatus {
        match self.code {
            Some(c) if c != 0 => CallStatus::Failed,
            _ => classify_call(self.device_type, self.code),
        }
    }
}
#[derive(Clone, Debug)]
pub enum CtrlError {
    AuthFailed(String),
    BusinessFailed { code: Option<i64>, detail: String },
    UnknownOutcome(String),
    Timeout,
    Connect(String),
    Http { status: u16, detail: String },
    Malformed(String),
    Blocked(String),
    ConfirmRequired,
}
impl std::fmt::Display for CtrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CtrlError::Timeout => write!(f, "设备请求超时"),
            CtrlError::ConfirmRequired => write!(f, "危险操作未确认"),
            CtrlError::Blocked(d) => write!(f, "目标地址被拦截: {}", redact(d)),
            CtrlError::AuthFailed(d) => write!(f, "设备认证失败: {}", redact(d)),
            CtrlError::BusinessFailed { code, detail } => {
                write!(f, "设备业务失败 code={code:?}: {}", redact(detail))
            }
            CtrlError::UnknownOutcome(d) => write!(f, "设备应答结果未知: {}", redact(d)),
            CtrlError::Connect(d) => write!(f, "连接设备失败: {}", redact(d)),
            CtrlError::Http { status, detail } => {
                write!(f, "设备 HTTP {status}: {}", redact(detail))
            }
            CtrlError::Malformed(d) => write!(f, "设备应答畸形: {}", redact(d)),
        }
    }
}
impl std::error::Error for CtrlError {}

/// 脱敏：把 token/password/passwd/pwd/authorization 等键的值打码。
/// 覆盖 query（k=v&）、JSON（"k":"v" / "k": "v"）、表单与 Authorization 头形态。
pub fn redact(s: &str) -> String {
    crate::devices::redact_sensitive_text(s)
}

const MAX_BODY: usize = 2 * 1024 * 1024;
/// token 缓存有效期 30 分钟；过期按未命中处理并移除。
const TOKEN_CACHE_TTL: Duration = Duration::from_secs(30 * 60);
/// token 缓存最多 256 条；新增且已满时整体清空（低风险实现）。
const TOKEN_CACHE_MAX: usize = 256;

#[derive(Clone)]
pub struct CtrlClient {
    pub timeout: Duration,
    pub allow_loopback: bool,
    http: reqwest::Client,
    /// token 缓存 key = 规范化 base_url + '\n' + user，值 = (token, 写入时刻)
    tokens: Arc<Mutex<HashMap<String, (String, Instant)>>>,
}

impl CtrlClient {
    pub fn new(timeout: Duration, allow_loopback: bool) -> Self {
        // 禁止降级为 reqwest::Client::new()（会重新启用重定向并继承环境代理，破坏 SSRF 边界）；
        // 保持 Self 签名兼容既有调用点，构造失败时直接 fail-fast 报错。
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(timeout)
            .connect_timeout(timeout.min(Duration::from_secs(3)))
            .build()
            .expect("构造 HTTP 客户端失败");
        Self {
            timeout,
            allow_loopback,
            http,
            tokens: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// SSRF allowlist：base_url host 必须私网 IP 字面量；域名/公网 Blocked；
    /// 回环仅 allow_loopback 放行。返回规范化 base（无尾斜杠）。
    pub fn validate_base(&self, base_url: &str) -> Result<String, CtrlError> {
        let url = reqwest::Url::parse(base_url.trim())
            .map_err(|_| CtrlError::Blocked("base_url 不是合法 URL".into()))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(CtrlError::Blocked(format!(
                "不允许的 scheme: {}",
                url.scheme()
            )));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(CtrlError::Blocked("base_url 不得含凭据".into()));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(CtrlError::Blocked("base_url 不得含 query/fragment".into()));
        }
        if !matches!(url.path(), "" | "/") {
            return Err(CtrlError::Blocked("base_url 不得含路径".into()));
        }
        let host = url
            .host_str()
            .ok_or_else(|| CtrlError::Blocked("base_url 缺 host".into()))?;
        let ip: IpAddr = host
            .trim_matches(|c| c == '[' || c == ']')
            .parse()
            .map_err(|_| CtrlError::Blocked("设备地址必须是 IP 字面量，域名拒绝".into()))?;
        if ip.is_loopback() {
            if self.allow_loopback {
                return Ok(base_url.trim().trim_end_matches('/').to_string());
            }
            return Err(CtrlError::Blocked(
                "回环地址未放行（BMDEVALLOWLOOPBACK）".into(),
            ));
        }
        let private = match ip {
            IpAddr::V4(v4) => v4.is_private(),
            // fc00::/7 unique-local；链路本地 fe80::/10 不放行（对齐原版 §1.5）
            IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00,
        };
        if !private || ip.is_unspecified() || ip.is_multicast() {
            return Err(CtrlError::Blocked(format!(
                "设备 IP 不在允许的私网范围内: {ip}"
            )));
        }
        Ok(base_url.trim().trim_end_matches('/').to_string())
    }

    fn cache_key(base: &str, user: &str) -> String {
        format!("{base}\n{user}")
    }
    pub fn clear_cached_token(&self, t: &DeviceTarget) {
        if let Ok(base) = self.validate_base(&t.base_url) {
            self.tokens
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&Self::cache_key(&base, &t.user));
        }
    }

    /// POST /mgr?a=getHtmlData_passwdMgr（Digest）抓 TOKEN，剥 HTML 标签。
    /// body 逐字复刻原版 E2 硬编码百分号编码（device-protocol §1.6/§2）。
    pub async fn fetch_token(&self, t: &DeviceTarget) -> Result<String, CtrlError> {
        let base = self.validate_base(&t.base_url)?;
        let uri = "/mgr?a=getHtmlData_passwdMgr";
        let body: &'static [u8] = b"keys=%7B%22keys%22%3A%5B%22TOKEN%22%5D%7D";
        let (status, text) = self
            .digest_request(t, &base, "POST", uri, Some(body))
            .await?;
        if status != 200 {
            return Err(CtrlError::Http {
                status,
                detail: truncate(&redact(&text), 200),
            });
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| CtrlError::Malformed("passwdMgr 应答非 JSON".into()))?;
        let obj = v
            .as_object()
            .ok_or_else(|| CtrlError::Malformed("passwdMgr 应答非对象".into()))?;
        // 原版不查 success；Rust 版 success=false 不采信（§5.6 T-13，有意偏离修假成功）
        if obj.get("success") == Some(&Value::Bool(false)) {
            return Err(CtrlError::BusinessFailed {
                code: None,
                detail: "passwdMgr success=false".into(),
            });
        }
        let raw_tok = obj
            .get("data")
            .and_then(|d| d.get("TOKEN"))
            .and_then(|x| x.as_str())
            .ok_or_else(|| CtrlError::Malformed("passwdMgr 应答缺 data.TOKEN 字符串".into()))?;
        let token = strip_tags(raw_tok).trim().to_string();
        if token.is_empty() {
            return Err(CtrlError::Malformed("passwdMgr TOKEN 为空".into()));
        }
        store_token(&self.tokens, Self::cache_key(&base, &t.user), token.clone());
        Ok(token)
    }

    /// 通用 /ctrl 调用：GET /ctrl?token=&cmd=&p1..p7。
    /// token 顺序：缓存（TTL 30 分钟）→ target.token → fetch_token。
    /// token 失效（HTTP401，或 code=100 且 type=401/note 含 invalid token）清缓存重抓重试一次，不循环。
    /// 业务判定绝不假成功：仅整数 code=0 成功；code!=0 BusinessFailed；缺 code/非 JSON Malformed。
    pub async fn call(
        &self,
        t: &DeviceTarget,
        cmd: &str,
        p: &[&str],
    ) -> Result<CtrlOutcome, CtrlError> {
        self.call_typed(t, cmd, p).await.map_err(|f| f.error)
    }

    /// v5.1.1：同 `call`，但失败时完整透传设备 type/subType/code/note
    /// （拨号/挂机状态语义用）。token 失效刷新重试语义与 `call` 一致。
    pub async fn call_typed(
        &self,
        t: &DeviceTarget,
        cmd: &str,
        p: &[&str],
    ) -> Result<CtrlOutcome, CtrlFailure> {
        let base = self.validate_base(&t.base_url).map_err(CtrlFailure::bare)?;
        if cmd.is_empty()
            || !cmd
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(CtrlFailure::bare(CtrlError::Malformed(format!(
                "cmd 非法: {}",
                redact(cmd)
            ))));
        }
        if p.len() > 7 {
            return Err(CtrlFailure::bare(CtrlError::Malformed(
                "p 参数最多 7 个（p1..p7）".into(),
            )));
        }
        let key = Self::cache_key(&base, &t.user);
        let cached = cached_token(&self.tokens, &key);
        let token = match cached.or_else(|| t.token.clone().filter(|s| !s.trim().is_empty())) {
            Some(tok) => tok,
            None => self.fetch_token(t).await.map_err(CtrlFailure::bare)?,
        };
        match self.call_once(&base, &token, cmd, p).await {
            Err(f) if is_token_invalid(&f) => {
                self.tokens
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&key);
                let fresh = self.fetch_token(t).await.map_err(CtrlFailure::bare)?;
                self.call_once(&base, &fresh, cmd, p).await
            }
            other => other,
        }
    }

    pub async fn call_dangerous(
        &self,
        t: &DeviceTarget,
        cmd: &str,
        p: &[&str],
        confirmed: bool,
    ) -> Result<CtrlOutcome, CtrlError> {
        if !confirmed {
            return Err(CtrlError::ConfirmRequired);
        }
        self.call(t, cmd, p).await
    }

    /// 批量 helper（供 B 路）：并发上限 + 错峰启动，保序逐项 Result。
    /// 签名：call_many(items: Vec<(DeviceTarget, String, Vec<String>)>,
    ///        max_concurrency: usize, stagger: Duration)
    ///        -> Vec<Result<CtrlOutcome, CtrlError>>
    /// stagger 为相邻任务启动间隔（第 i 项延迟 i*stagger 后再抢并发许可）。
    pub async fn call_many(
        &self,
        items: Vec<(DeviceTarget, String, Vec<String>)>,
        max_concurrency: usize,
        stagger: Duration,
    ) -> Vec<Result<CtrlOutcome, CtrlError>> {
        let sem = Arc::new(tokio::sync::Semaphore::new(max_concurrency.max(1)));
        let mut handles = Vec::with_capacity(items.len());
        for (i, (t, cmd, p)) in items.into_iter().enumerate() {
            let client = self.clone();
            let sem = sem.clone();
            handles.push(tokio::spawn(async move {
                if !stagger.is_zero() && i > 0 {
                    tokio::time::sleep(stagger * (i as u32)).await;
                }
                let _permit = sem.acquire_owned().await;
                let pref: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
                client.call(&t, &cmd, &pref).await
            }));
        }
        let mut out = Vec::with_capacity(handles.len());
        for h in handles {
            out.push(match h.await {
                Ok(r) => r,
                Err(e) => Err(CtrlError::UnknownOutcome(format!("批量任务异常: {e}"))),
            });
        }
        out
    }

    async fn call_once(
        &self,
        base: &str,
        token: &str,
        cmd: &str,
        p: &[&str],
    ) -> Result<CtrlOutcome, CtrlFailure> {
        let mut qs = format!("token={}&cmd={}", pct_encode(token), pct_encode(cmd));
        for (i, v) in p.iter().enumerate() {
            qs.push_str(&format!("&p{}={}", i + 1, pct_encode(v)));
        }
        let url = format!("{base}/ctrl?{qs}");
        let resp = self
            .http
            .get(&url)
            .timeout(self.timeout)
            .send()
            .await
            .map_err(|e| CtrlFailure::bare(map_reqwest_err(&e)))?;
        let status = resp.status().as_u16();
        let text = read_body(resp).await.map_err(CtrlFailure::bare)?;
        if status == 401 {
            return Err(CtrlFailure::bare(CtrlError::AuthFailed(
                "ctrl HTTP 401（token 可能失效）".into(),
            )));
        }
        if status != 200 {
            return Err(CtrlFailure::bare(CtrlError::Http {
                status,
                detail: truncate(&redact(&text), 200),
            }));
        }
        let raw: Value = serde_json::from_str(&text).map_err(|_| {
            CtrlFailure::bare(CtrlError::Malformed(format!(
                "ctrl 应答非 JSON: {}",
                truncate(&redact(&text), 120)
            )))
        })?;
        let obj = raw.as_object().ok_or_else(|| {
            CtrlFailure::bare(CtrlError::Malformed("ctrl 应答非 JSON 对象".into()))
        })?;
        // v5.1.1：type/subType/note 完整透传（非整数 type/subType 视为缺失，
        // 不猜测；note 脱敏截断后透传）。
        let device_type = obj.get("type").and_then(|v| v.as_i64());
        let sub_type = obj.get("subType").and_then(|v| v.as_i64());
        let note = truncate(
            &redact(obj.get("note").and_then(|n| n.as_str()).unwrap_or("")),
            200,
        );
        // code 必须整数；字符串 "0"/布尔/缺失一律畸形，绝不假成功（修原版 teldial 假成功面）
        let code = match obj.get("code") {
            Some(v) => v.as_i64().ok_or_else(|| CtrlFailure {
                error: CtrlError::Malformed(format!(
                    "ctrl code 非整数: {}",
                    redact(&v.to_string())
                )),
                device_type,
                sub_type,
                code: None,
                note: note.clone(),
            })?,
            None => {
                return Err(CtrlFailure {
                    error: CtrlError::Malformed("ctrl 应答缺 code".into()),
                    device_type,
                    sub_type,
                    code: None,
                    note,
                })
            }
        };
        if code != 0 {
            // v5.1.1（08）：仅 askhttplog 的 402/74/200 是日志遍历终止
            // （无记录），映射为特殊结果；其他命令/形态同 code 仍业务错误。
            if cmd == "askhttplog"
                && device_type == Some(402)
                && sub_type == Some(74)
                && code == 200
            {
                let value = obj.get("val").cloned().unwrap_or_else(|| raw.clone());
                return Ok(CtrlOutcome {
                    code,
                    value,
                    raw,
                    device_type,
                    sub_type,
                    note,
                    no_record: true,
                });
            }
            return Err(CtrlFailure {
                error: CtrlError::BusinessFailed {
                    code: Some(code),
                    detail: note.clone(),
                },
                device_type,
                sub_type,
                code: Some(code),
                note,
            });
        }
        let value = obj.get("val").cloned().unwrap_or_else(|| raw.clone());
        Ok(CtrlOutcome {
            code,
            value,
            raw,
            device_type,
            sub_type,
            note,
            no_record: false,
        })
    }

    /// Digest 流程：无认证请求 → 401+challenge → 带 Authorization 重发一次；
    /// stale=true 再多一次；其余第二次 401 直接 AuthFailed，不循环、不 preemptive。
    async fn digest_request(
        &self,
        t: &DeviceTarget,
        base: &str,
        method: &str,
        uri: &str,
        body: Option<&'static [u8]>,
    ) -> Result<(u16, String), CtrlError> {
        let url = format!("{base}{uri}");
        let mut auth: Option<String> = None;
        let mut stale_retried = false;
        loop {
            let mut req = match method {
                "POST" => self.http.post(&url),
                _ => self.http.get(&url),
            }
            .timeout(self.timeout);
            if let Some(b) = body {
                req = req
                    .header(
                        reqwest::header::CONTENT_TYPE,
                        "application/x-www-form-urlencoded",
                    )
                    .body(b.to_vec());
            }
            if let Some(a) = &auth {
                req = req.header(reqwest::header::AUTHORIZATION, a);
            }
            let resp = req.send().await.map_err(|e| map_reqwest_err(&e))?;
            let status = resp.status().as_u16();
            if status != 401 {
                let text = read_body(resp).await?;
                return Ok((status, text));
            }
            // 401：解析 challenge
            let headers: Vec<String> = resp
                .headers()
                .get_all(reqwest::header::WWW_AUTHENTICATE)
                .iter()
                .filter_map(|v| v.to_str().ok().map(|s| s.to_string()))
                .collect();
            let _ = read_body(resp).await;
            let challenge = headers
                .iter()
                .find_map(|h| parse_digest_challenge(h))
                .ok_or_else(|| CtrlError::AuthFailed("401 无 Digest challenge".into()))?;
            // 强制校验 realm 为 asyncesp，防恶意内网主机冒充设备套取 Digest 凭据
            if challenge.realm != "asyncesp" {
                return Err(CtrlError::AuthFailed("设备 realm 不匹配".into()));
            }
            if auth.is_some() {
                // 已带认证仍 401：仅 stale=true 允许再试一次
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
                &t.user,
                &t.password,
                body,
            )?);
        }
    }
}

/// 取缓存 token：过期按未命中处理并移除（毒化互斥锁恢复）。
fn cached_token(
    tokens: &Mutex<HashMap<String, (String, Instant)>>,
    key: &str,
) -> Option<String> {
    let mut guard = tokens.lock().unwrap_or_else(|e| e.into_inner());
    match guard.get(key) {
        Some((tok, at)) if at.elapsed() < TOKEN_CACHE_TTL => Some(tok.clone()),
        Some(_) => {
            guard.remove(key);
            None
        }
        None => None,
    }
}

/// 写缓存 token：新增且已满 256 条时整体清空（低风险实现）。
fn store_token(tokens: &Mutex<HashMap<String, (String, Instant)>>, key: String, token: String) {
    let mut guard = tokens.lock().unwrap_or_else(|e| e.into_inner());
    if !guard.contains_key(&key) && guard.len() >= TOKEN_CACHE_MAX {
        guard.clear();
    }
    guard.insert(key, (token, Instant::now()));
}

/// token 失效判定（只认明确契约，防非幂等命令被设备应答触发重放）：
/// AuthFailed（HTTP401）恒失效；业务失败仅 code=100 且同时满足 type=401 或
/// note 含 "invalid token" 才判定。其他任意 code 即使 note/detail 含
/// "invalid token" 也不判定——已执行的 teldial/restart/发短信不得因设备
/// 应答文本被自动重发一次。
fn is_token_invalid(f: &CtrlFailure) -> bool {
    match &f.error {
        CtrlError::AuthFailed(_) => true,
        CtrlError::BusinessFailed {
            code: Some(100), ..
        } => f.device_type == Some(401) || f.note.to_ascii_lowercase().contains("invalid token"),
        _ => false,
    }
}

fn map_reqwest_err(e: &reqwest::Error) -> CtrlError {
    if e.is_timeout() {
        CtrlError::Timeout
    } else if e.is_connect() {
        CtrlError::Connect(redact(&e.to_string()))
    } else {
        // 请求可能已到达设备，结果未知，绝不映射成功
        CtrlError::UnknownOutcome(redact(&e.to_string()))
    }
}

/// 流式有界读取设备响应体（上限 MAX_BODY = 2MiB）：
/// 先检查 Content-Length，再逐块累加，超限立即返回错误并丢弃连接，防恶意设备流式大包 OOM。
pub async fn read_body(mut resp: reqwest::Response) -> Result<String, CtrlError> {
    if let Some(len) = resp.content_length().filter(|&len| len > MAX_BODY as u64) {
        return Err(CtrlError::Malformed(format!("应答体超上限 {len} 字节")));
    }
    let cap = resp
        .content_length()
        .map(|n| n.min(64 * 1024) as usize)
        .unwrap_or(0);
    let mut buf = Vec::with_capacity(cap);
    while let Some(chunk) = resp.chunk().await.map_err(|e| map_reqwest_err(&e))? {
        let next_len = buf.len().saturating_add(chunk.len());
        if next_len > MAX_BODY {
            return Err(CtrlError::Malformed(format!(
                "应答体超上限 {next_len} 字节"
            )));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect::<String>() + "…"
    }
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// RFC3986 百分号编码（unreserved 直通，其余 %XX，空格 %20）。
/// 与 httpx params 编码细节的对齐待真机（§2 E4/§6-V5）。
pub fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn pct_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            // 按字节切片 + from_utf8 校验，防 % 后跟多字节 UTF-8 字符按字节切 &str 时 panic
            if let Some(v) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------- Digest（RFC 7616） ----------

#[derive(Clone, Debug, Default)]
pub struct DigestChallenge {
    pub realm: String,
    pub nonce: String,
    pub qop: Option<String>,
    pub algorithm: Option<String>,
    pub opaque: Option<String>,
    pub stale: bool,
}

/// 解析 WWW-Authenticate 头；非 Digest 或缺 realm/nonce 返回 None。
/// 容忍参数序、空格、引号/无引号值。
pub fn parse_digest_challenge(header: &str) -> Option<DigestChallenge> {
    let rest = header.trim();
    let rest = rest.strip_prefix("Digest").or_else(|| {
        // 大小写不敏感地找 Digest 前缀（原版探测大小写敏感，此处客户端宽容）；
        // 按字节切片 + from_utf8 防多字节 UTF-8 落在第 6 字节边界触发 panic
        let prefix = rest
            .as_bytes()
            .get(..6)
            .and_then(|b| std::str::from_utf8(b).ok())?;
        if prefix.eq_ignore_ascii_case("digest") {
            rest.get(6..)
        } else {
            None
        }
    })?;
    let params = parse_auth_params(rest);
    let get = |k: &str| {
        params
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.clone())
    };
    Some(DigestChallenge {
        realm: get("realm")?,
        nonce: get("nonce")?,
        qop: get("qop"),
        algorithm: get("algorithm"),
        opaque: get("opaque"),
        stale: get("stale")
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false),
    })
}

/// 解析 k=v, k="v,含逗号" 形式的参数表（Digest challenge 与 Authorization 共用）。
pub fn parse_auth_params(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let kstart = i;
        while i < bytes.len() && bytes[i] != b'=' && bytes[i] != b',' {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            break;
        }
        let key = s[kstart..i].trim().to_string();
        i += 1;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        let value = if i < bytes.len() && bytes[i] == b'"' {
            i += 1;
            let mut v = String::new();
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 1;
                }
                let ch_len = s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                v.push_str(&s[i..i + ch_len]);
                i += ch_len;
            }
            i += 1; // 跳过闭引号
            v
        } else {
            let vstart = i;
            while i < bytes.len() && bytes[i] != b',' {
                i += 1;
            }
            s[vstart..i].trim().to_string()
        };
        if !key.is_empty() {
            out.push((key, value));
        }
    }
    out
}

fn hash_hex(algorithm: &str, data: &str) -> Option<String> {
    use sha2::Digest as _;
    let digest: Vec<u8> = match algorithm {
        "MD5" | "MD5-sess" => <md5::Md5 as md5::Digest>::digest(data.as_bytes()).to_vec(),
        "SHA-256" | "SHA-256-sess" => sha2::Sha256::digest(data.as_bytes()).to_vec(),
        "SHA-512-256" | "SHA-512-256-sess" => sha2::Sha512_256::digest(data.as_bytes()).to_vec(),
        _ => return None,
    };
    Some(digest.iter().map(|b| format!("{b:02x}")).collect())
}

static CNONCE_COUNTER: AtomicU64 = AtomicU64::new(0);
fn make_cnonce() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = CNONCE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let seed = format!("{now}-{n}-{}", std::process::id());
    hash_hex("MD5", &seed).unwrap()[..16].to_string()
}

/// 计算 Authorization 头值。algorithm 缺省 MD5；支持 MD5/MD5-sess/SHA-256(-sess)/SHA-512-256(-sess)；
/// qop 优先 auth，其次 auth-int（需 body），无 qop 走 RFC2069 公式；opaque 原样回显。
pub fn digest_authorization(
    ch: &DigestChallenge,
    method: &str,
    uri: &str,
    user: &str,
    password: &str,
    body: Option<&[u8]>,
) -> Result<String, CtrlError> {
    let algorithm = ch.algorithm.clone().unwrap_or_else(|| "MD5".to_string());
    let sess = algorithm.to_ascii_lowercase().ends_with("-sess");
    let cnonce = make_cnonce();
    let nc = "00000001";
    let h = |data: &str| {
        hash_hex(&algorithm, data)
            .ok_or_else(|| CtrlError::AuthFailed(format!("不支持的 Digest algorithm: {algorithm}")))
    };
    let mut ha1 = h(&format!("{user}:{}:{password}", ch.realm))?;
    if sess {
        ha1 = h(&format!("{ha1}:{}:{cnonce}", ch.nonce))?;
    }
    let qop_choice: Option<&str> = match &ch.qop {
        None => None,
        Some(q) => {
            let opts: Vec<&str> = q.split(',').map(|x| x.trim()).collect();
            if opts.contains(&"auth") {
                Some("auth")
            } else if opts.contains(&"auth-int") {
                Some("auth-int")
            } else {
                return Err(CtrlError::AuthFailed(format!("不支持的 Digest qop: {q}")));
            }
        }
    };
    let ha2 = if qop_choice == Some("auth-int") {
        let body_hash = {
            let b = body.unwrap_or(&[]);
            // body 是字节，借 Latin-1 映射过 hash_hex 的 &str 接口会改变字节；单独算
            use sha2::Digest as _;
            let d: Vec<u8> = match algorithm.as_str() {
                "MD5" | "MD5-sess" => <md5::Md5 as md5::Digest>::digest(b).to_vec(),
                "SHA-256" | "SHA-256-sess" => sha2::Sha256::digest(b).to_vec(),
                "SHA-512-256" | "SHA-512-256-sess" => sha2::Sha512_256::digest(b).to_vec(),
                _ => {
                    return Err(CtrlError::AuthFailed(format!(
                        "不支持的 Digest algorithm: {algorithm}"
                    )))
                }
            };
            d.iter().map(|x| format!("{x:02x}")).collect::<String>()
        };
        h(&format!("{method}:{uri}:{body_hash}"))?
    } else {
        h(&format!("{method}:{uri}"))?
    };
    let response = match qop_choice {
        Some(qop) => h(&format!("{ha1}:{}:{nc}:{cnonce}:{qop}:{ha2}", ch.nonce))?,
        None => h(&format!("{ha1}:{}:{ha2}", ch.nonce))?,
    };
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let mut out = format!(
        "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", response=\"{}\", algorithm={}",
        esc(user),
        esc(&ch.realm),
        esc(&ch.nonce),
        esc(uri),
        response,
        algorithm
    );
    if let Some(qop) = qop_choice {
        out.push_str(&format!(", qop={qop}, nc={nc}, cnonce=\"{cnonce}\""));
    } else if sess {
        out.push_str(&format!(", cnonce=\"{cnonce}\""));
    }
    if let Some(opaque) = &ch.opaque {
        out.push_str(&format!(", opaque=\"{}\"", esc(opaque)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tokens_poisoned_mutex_recovers() {
        let (addr, handle) =
            crate::mock_device::spawn_mock(crate::mock_device::MockConfig::default()).await;
        let client = CtrlClient::new(Duration::from_secs(3), true);
        let target = DeviceTarget {
            base_url: format!("http://{addr}"),
            user: "admin".into(),
            password: "mock-pass".into(),
            token: None,
        };

        let tokens = Arc::clone(&client.tokens);
        let _ = std::thread::spawn(move || {
            let _guard = tokens.lock().unwrap();
            panic!("intentional poison for test");
        })
        .join();
        assert!(client.tokens.is_poisoned());

        client.clear_cached_token(&target);
        let tok = client
            .fetch_token(&target)
            .await
            .expect("fetch_token should recover from poisoned tokens mutex");
        assert_eq!(tok, "mock-token");

        let out = client
            .call(&target, "ping", &[])
            .await
            .expect("call with cached token should succeed after poison");
        assert_eq!(out.code, 0);

        handle.rotate_token("rotated-after-poison");
        let out2 = client
            .call(&target, "ping", &[])
            .await
            .expect("call should remove stale token and re-fetch after poison");
        assert_eq!(out2.code, 0);
    }

    fn biz_failure(code: i64, detail: &str, device_type: Option<i64>, note: &str) -> CtrlFailure {
        CtrlFailure {
            error: CtrlError::BusinessFailed {
                code: Some(code),
                detail: detail.into(),
            },
            device_type,
            sub_type: None,
            code: Some(code),
            note: note.into(),
        }
    }

    #[test]
    fn token_invalid_requires_401_or_invalid_token_note() {
        // code=100 但 type 非 401 且 note 无 invalid token：不是 token 失效。
        assert!(!is_token_invalid(&biz_failure(100, "", Some(402), "")));
        assert!(!is_token_invalid(&biz_failure(100, "", None, "设备忙")));
        // 其他 code 即使 type=401 也不按 token 失效处理。
        assert!(!is_token_invalid(&biz_failure(1, "设备忙", Some(401), "")));
        // 真实契约：type=401 + code=100，或 note="Invalid token."。
        assert!(is_token_invalid(&biz_failure(100, "", Some(401), "")));
        assert!(is_token_invalid(&biz_failure(100, "", None, "Invalid token.")));
        // HTTP 401 传输层失败恒失效。
        assert!(is_token_invalid(&CtrlFailure::bare(CtrlError::AuthFailed(
            "401".into()
        ))));
        // P2-3 回归：非 100 的任意 code 即使 detail/note 含 invalid token
        // 也不判定失效，防已执行的非幂等命令被设备应答触发重放。
        assert!(!is_token_invalid(&biz_failure(
            7,
            "invalid token",
            None,
            ""
        )));
        assert!(!is_token_invalid(&biz_failure(
            7,
            "",
            Some(402),
            "invalid token"
        )));
        assert!(!is_token_invalid(&biz_failure(
            1,
            "Invalid token.",
            Some(401),
            "Invalid token."
        )));
    }

    #[test]
    fn token_cache_expires_and_caps_entries() {
        let tokens: Mutex<HashMap<String, (String, Instant)>> = Mutex::new(HashMap::new());
        store_token(&tokens, "k".into(), "v".into());
        assert_eq!(cached_token(&tokens, "k").as_deref(), Some("v"));
        // 过期条目按未命中处理并移除。
        tokens.lock().unwrap().insert(
            "old".into(),
            (
                "stale".into(),
                Instant::now() - TOKEN_CACHE_TTL - Duration::from_secs(1),
            ),
        );
        assert!(cached_token(&tokens, "old").is_none());
        assert!(!tokens.lock().unwrap().contains_key("old"));
        // 最多 256 条：满后新增触发整体清空。
        {
            let mut guard = tokens.lock().unwrap();
            guard.clear();
            for i in 0..TOKEN_CACHE_MAX {
                guard.insert(format!("k{i}"), ("t".into(), Instant::now()));
            }
        }
        store_token(&tokens, "new".into(), "t".into());
        let guard = tokens.lock().unwrap();
        assert_eq!(guard.len(), 1);
        assert!(guard.contains_key("new"));
    }
}
