//! 配置加载：环境变量优先，其次 `BMCONFIG` 指向的配置文件。
//!
//! 变量名与原版 `backend/config.py` 对齐（BMUIUSER/BMUIPASS/BMDB/BMSTATIC/
//! BMTOKENTTL/BMAUTHCOOKIE/BMCSRFCOOKIE/BMCOOKIESECURE/BMCOOKIESAMESITE），
//! 端口沿用原版 start.sh 的 `SERVER_PORT`（默认 8000）。
//!
//! 密码特殊字符安全（原版 P0-4）：配置文件由本进程按 `KEY=VALUE` 逐行字面
//! 解析——不经 shell `source`、不经 sed/awk 模板替换，值中的 `$`、引号、
//! `&`、`|`、`;`、`#`、反引号等一律按字面保留，永不执行、永不展开。
//! 环境变量同理直接读取。因此强口令含任意特殊字符都不会注入或被改义。
//! 唯一限制：值不能含换行（逐行格式），含换行的口令请走环境变量。

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

#[derive(Clone)]
pub struct Config {
    pub ui_user: String,
    /// 明文口令仅在首次初始化时用于生成 argon2 哈希并落库；之后以 DB 中
    /// 的哈希为准（改密真正生效，见 auth/db 模块说明）。进程内不长期保存
    /// 之外的用途，日志永不打印。
    pub ui_pass: String,
    pub db_path: PathBuf,
    pub require_existing_db: bool,
    /// 首次安装默认直接引导，可选择内网直连或设置码模式。
    pub setup_code_required: bool,
    pub setup_lan_only: bool,
    /// Distinguish an operator explicitly selecting open from the fresh-install default.
    pub setup_explicit_open: bool,
    pub scan_cidr: String,
    /// BMSTATIC 外部静态目录覆盖；None=用二进制内嵌前端（阶段3）。
    pub static_dir: Option<PathBuf>,
    pub token_ttl_seconds: i64,
    pub auth_cookie_name: String,
    pub csrf_cookie_name: String,
    pub cookie_secure: bool,
    pub cookie_samesite: String,
    pub port: u16,
    /// 仅本地开发显式放行默认口令（原版同名开关）。默认 false。
    pub insecure_default_password: bool,
    /// 阶段1：仅开发/mock 放行回环设备地址（BMDEVALLOWLOOPBACK=1），生产默认关。
    pub dev_allow_loopback: bool,
    /// 阶段1：/ctrl 单请求超时毫秒（BMCTRLTIMEOUTMS，默认 8000）。
    pub ctrl_timeout_ms: u64,
    /// 阶段2 D路：/metrics Bearer token（BMMETRICS_TOKEN，原版同名）。
    /// 默认空 = metrics 关闭（404）；非空才启用。建议 ≥32 字符随机串，
    /// 经 env/配置文件传入，永不进日志/argv。Debug 输出已脱敏（见下）。
    pub metrics_token: String,
    /// v1.2 A路：设备推送接收密钥（BMPUSHSECRET）。空 = 推送接收
    /// 禁用（接收端点 404，与未部署无异）；建议 ≥32 字符随机串。
    /// 设备经 X-Push-Secret / Authorization: Bearer 头或路径
    /// /api/push/{secret} 携带（路径形态有日志泄漏风险，见 push.rs）。
    /// 永不进日志/argv/API 响应，Debug 已脱敏。
    pub push_secret: String,
    /// v1.2 A路：心跳在线窗口秒（BMHEARTBEATWINDOWSECS，默认 2700 = 45 分钟，
    /// 必须正整数）。998/100 心跳 touch lastSeen；在线派生融合
    /// 说明见 devices::ONLINE_WINDOW_SECS 与 push status 暴露。
    /// v5.4.2 起默认由 300 调为 2700：探活间隔改为 40 分钟后，窗口必须
    /// 大于间隔（否则设备会在两次探活之间反复掉线）；2700 = 2400 + 300，
    /// 单轮失败仍可能使时间窗到期；后台探活对暂时的网络失败会重试一次。
    pub heartbeat_window_secs: i64,
    /// v5.4.1：后台定时探活间隔秒（BMPROBEINTERVALSECS，默认 2400 = 40 分钟；
    /// 0 = 关闭探活）。Rust 版在线状态由 lastSeen 派生，但设备是被动
    /// HTTP 服务、不会自己上报，若不探活则超过 BMHEARTBEATWINDOWSECS
    /// 后全部误判离线。探活成功即 touch lastSeen（source=probe）。
    /// 约束：本值必须 < heartbeat_window_secs，否则设备会在两次探活之间
    /// 反复 online/offline（启动时会检查并告警）。
    pub probe_interval_secs: i64,
    /// v1.2 A路：推送事件保留天数（BMPUSHRETENTIONDAYS，默认 90；
    /// 0 = 不自动清理，仅配置登记）。>0 时启动清理过期
    /// push_events/sms_inbox（lib.rs AppState::new）。
    pub push_retention_days: i64,
}

/// 手写 Debug：ui_pass / metrics_token 只报是否已设置，防日志误打明文
/// （derive(Debug) 会把口令与 token 原样输出，阶段2 安全审查修复）。
impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("ui_user", &self.ui_user)
            .field(
                "ui_pass",
                &if self.ui_pass.is_empty() {
                    "<unset>"
                } else {
                    "***"
                },
            )
            .field("db_path", &self.db_path)
            .field("static_dir", &self.static_dir)
            .field("token_ttl_seconds", &self.token_ttl_seconds)
            .field("auth_cookie_name", &self.auth_cookie_name)
            .field("csrf_cookie_name", &self.csrf_cookie_name)
            .field("cookie_secure", &self.cookie_secure)
            .field("cookie_samesite", &self.cookie_samesite)
            .field("port", &self.port)
            .field("insecure_default_password", &self.insecure_default_password)
            .field("dev_allow_loopback", &self.dev_allow_loopback)
            .field("ctrl_timeout_ms", &self.ctrl_timeout_ms)
            .field(
                "metrics_token",
                &if self.metrics_token.is_empty() {
                    "<unset>"
                } else {
                    "***"
                },
            )
            .field(
                "push_secret",
                &if self.push_secret.is_empty() {
                    "<unset>"
                } else {
                    "***"
                },
            )
            .field("heartbeat_window_secs", &self.heartbeat_window_secs)
            .field("probe_interval_secs", &self.probe_interval_secs)
            .field("push_retention_days", &self.push_retention_days)
            .finish()
    }
}

#[derive(Debug)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for ConfigError {}

/// 已知占位/模板值判定（v5.2.1 P1-17）：env.example 旧占位
/// `CHANGE_ME_STRONG_PASSWORD`、README 的 `<强口令>` 等照抄未改
/// 即已知口令，必须拒绝启动而不是当真口令用。判定口径：
/// - 归一化（小写、去非字母数字）后命中已知占位词表；
/// - 整体为 `<...>` / `{{...}}` / `${...}` 模板形态。
/// 真强口令含特殊字符不受影响（词表为完整归一化等值匹配，
/// 不是子串匹配，如 `ChangeMe!2026#x` 归一化后不等于词表项）。
pub fn is_placeholder_secret(value: &str) -> bool {
    let v = value.trim();
    if v.is_empty() {
        return false;
    }
    if (v.starts_with('<') && v.ends_with('>') && v.len() > 2)
        || (v.starts_with("{{") && v.ends_with("}}"))
        || (v.starts_with("${") && v.ends_with('}'))
    {
        return true;
    }
    let normalized: String = v
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    matches!(
        normalized.as_str(),
        "changemestrongpassword"
            | "changemepassword"
            | "changeme"
            | "replaceme"
            | "replacewithstrongpassword"
            | "yourpassword"
            | "yourstrongpassword"
            | "strongpassword"
            | "placeholder"
            | "placeholderpassword"
    )
}

fn truthy(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// 解析 `KEY=VALUE` 配置文件文本。字面解析：不展开变量、不执行命令、
/// 不处理转义；`#` 仅在行首（去空白后）作注释，值内 `#` 保留；
/// 值两侧成对的单/双引号会被剥掉一层（便于与 env 文件习惯兼容），
/// 引号内内容仍按字面保留。
pub fn parse_config_text(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_string();
        if key.is_empty() {
            continue;
        }
        let mut value = value.trim().to_string();
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            value = value[1..value.len() - 1].to_string();
        }
        map.insert(key, value);
    }
    map
}

impl Config {
    /// 从键值表构建（便于测试注入）。缺省值对齐原版 config.py。
    pub fn from_map(map: &HashMap<String, String>) -> Result<Self, ConfigError> {
        let get = |k: &str| map.get(k).cloned();
        // Some panels inject KEY= for fields left blank. Only ordinary
        // optional settings default here, not paths, passwords or cookie names.
        let optional = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        let db_path = get("BMDB").unwrap_or_else(|| "/opt/board-manager/data/data.db".to_string());
        // The volume checks and backup code require a real file, not a SQLite URI.
        if db_path.trim().is_empty() || db_path.trim() == ":memory:" || db_path.starts_with("file:") {
            return Err(ConfigError("BMDB 请指定持久卷内的数据库文件路径，不能留空或使用内存库、SQLite URI。请核对原挂载。".into()));
        }
        let ui_user = optional("BMUIUSER").unwrap_or_else(|| "admin".to_string());
        let ui_user = ui_user.trim().to_owned();
        // 缺省为空，只有服务入口确认的空库可使用数据卷设置码初始化。
        let ui_pass = get("BMUIPASS").unwrap_or_default();
        let token_ttl_seconds: i64 = match optional("BMTOKENTTL") {
            Some(v) => v
                .trim()
                .parse()
                .map_err(|_| ConfigError(format!("BMTOKENTTL 不是合法整数: {v:?}")))?,
            None => 2 * 60 * 60,
        };
        if token_ttl_seconds <= 0 {
            return Err(ConfigError("BMTOKENTTL 必须为正整数（秒）".to_string()));
        }
        let port: u16 = match optional("SERVER_PORT").or_else(|| optional("BMPORT")) {
            Some(v) if v.bytes().all(|b| b.is_ascii_digit()) => v
                .parse()
                .map_err(|_| ConfigError("SERVER_PORT 须为 1 到 65535 的整数".to_string()))?,
            Some(_) => {
                return Err(ConfigError(
                    "SERVER_PORT 仅允许数字，请移除空格或符号".to_string(),
                ))
            }
            None => 8000,
        };
        if port == 0 {
            return Err(ConfigError(
                "SERVER_PORT（或 BMPORT）须为 1 到 65535，不能使用随机端口 0".to_string(),
            ));
        }
        let mut cookie_samesite = get("BMCOOKIESAMESITE")
            .unwrap_or_else(|| "lax".to_string())
            .trim()
            .to_ascii_lowercase();
        if !matches!(cookie_samesite.as_str(), "lax" | "strict" | "none") {
            cookie_samesite = "lax".to_string();
        }
        let (setup_code_required, setup_lan_only, setup_explicit_open) = match get("BMSETUPMODE").unwrap_or_default().trim().to_ascii_lowercase().as_str() {
            "" => (false, false, false),
            "open" => (false, false, true),
            "lan" => (false, true, false),
            "code" => (true, false, false),
            _ => return Err(ConfigError("BMSETUPMODE 只支持 open、lan 或 code".into())),
        };
        let auth_cookie_name = get("BMAUTHCOOKIE").unwrap_or_else(|| "board_mgr_auth".to_string());
        let csrf_cookie_name = get("BMCSRFCOOKIE").unwrap_or_else(|| "board_mgr_csrf".to_string());
        // RFC 6265 cookie-name uses HTTP token; rejecting invalid names here
        // avoids silently constructing cookies that the browser will discard.
        let valid_cookie_name = |name: &str| {
            !name.is_empty()
                && name.bytes().all(|b| b.is_ascii_alphanumeric()
                    || b"!#$%&'*+-.^_`|~".contains(&b))
        };
        if !valid_cookie_name(&auth_cookie_name) || !valid_cookie_name(&csrf_cookie_name) {
            return Err(ConfigError("BMAUTHCOOKIE 和 BMCSRFCOOKIE 必须为有效的 HTTP token 名称".into()));
        }
        if auth_cookie_name == csrf_cookie_name {
            return Err(ConfigError("BMAUTHCOOKIE 和 BMCSRFCOOKIE 不能同名".into()));
        }
        let cfg = Config {
            ui_user,
            ui_pass,
            require_existing_db: crate::upgrade::require_db(
                &get("BMREQUIREDB").unwrap_or_default(),
            )
            .map_err(ConfigError)?,
            setup_code_required,
            setup_lan_only,
            setup_explicit_open,
            scan_cidr: get("BMSCANCIDR").unwrap_or_default(),
            db_path: PathBuf::from(db_path),
            static_dir: get("BMSTATIC")
                .filter(|v| !v.trim().is_empty())
                .map(PathBuf::from),
            token_ttl_seconds,
            auth_cookie_name,
            csrf_cookie_name,
            cookie_secure: get("BMCOOKIESECURE").map(|v| truthy(&v)).unwrap_or(false),
            cookie_samesite,
            port,
            insecure_default_password: get("BMINSECURE_DEFAULT_PASSWORD")
                .map(|v| truthy(&v))
                .unwrap_or(false),
            dev_allow_loopback: get("BMDEVALLOWLOOPBACK")
                .map(|v| truthy(&v))
                .unwrap_or(false),
            ctrl_timeout_ms: match optional("BMCTRLTIMEOUTMS") {
                Some(v) => v
                    .trim()
                    .parse()
                    .map_err(|_| ConfigError(format!("BMCTRLTIMEOUTMS 不是合法整数: {v:?}")))?,
                None => 8000,
            },
            // 两端空白剥除（env 文件习惯）；纯空白视为未设置=关闭。
            metrics_token: get("BMMETRICS_TOKEN")
                .map(|v| v.trim().to_string())
                .unwrap_or_default(),
            // 同 metrics_token：剥两端空白，纯空白=未设置=推送禁用。
            push_secret: get("BMPUSHSECRET")
                .map(|v| v.trim().to_string())
                .unwrap_or_default(),
            heartbeat_window_secs: match get("BMHEARTBEATWINDOWSECS") {
                Some(v) if !v.trim().is_empty() => {
                    let n: i64 = v.trim().parse().map_err(|_| {
                        ConfigError(format!("BMHEARTBEATWINDOWSECS 不是合法整数: {v:?}"))
                    })?;
                    if n <= 0 {
                        return Err(ConfigError(
                            "BMHEARTBEATWINDOWSECS 必须为正整数（秒）".to_string(),
                        ));
                    }
                    n
                }
                _ => 2700,
            },
            probe_interval_secs: match get("BMPROBEINTERVALSECS") {
                Some(v) if !v.trim().is_empty() => {
                    let n: i64 = v.trim().parse().map_err(|_| {
                        ConfigError(format!("BMPROBEINTERVALSECS 不是合法整数: {v:?}"))
                    })?;
                    if n < 0 {
                        return Err(ConfigError(
                            "BMPROBEINTERVALSECS 必须为非负整数（秒，0=关闭探活）".to_string(),
                        ));
                    }
                    n
                }
                _ => 2400,
            },
            push_retention_days: match get("BMPUSHRETENTIONDAYS") {
                Some(v) if !v.trim().is_empty() => {
                    let n: i64 = v.trim().parse().map_err(|_| {
                        ConfigError(format!("BMPUSHRETENTIONDAYS 不是合法整数: {v:?}"))
                    })?;
                    if !(0..=3650).contains(&n) {
                        return Err(ConfigError(
                            "BMPUSHRETENTIONDAYS 必须为 0 到 3650 的整数（天，0=不自动清理）"
                                .to_string(),
                        ));
                    }
                    n
                }
                _ => 90,
            },
        };
        cfg.validate_cookie()?;
        // P1-17：推送/metrics 密钥同理拒绝已知占位值——照抄模板
        // 占位启用等于用公开已知密钥。空值仍为禁用（合法）。
        // 本地开发显式放行开关与初始口令共用。
        if !cfg.insecure_default_password {
            if is_placeholder_secret(&cfg.push_secret) {
                return Err(ConfigError(
                    "拒绝启动：BMPUSHSECRET 为已知占位值。请设 >=32 字符强随机串，或留空禁用推送接收。"
                        .to_string(),
                ));
            }
            if is_placeholder_secret(&cfg.metrics_token) {
                return Err(ConfigError(
                    "拒绝启动：BMMETRICS_TOKEN 为已知占位值。请设 >=32 字符强随机串，或留空关闭 /metrics。"
                        .to_string(),
                ));
            }
        }
        Ok(cfg)
    }

    fn validate_cookie(&self) -> Result<(), ConfigError> {
        let auth_name = self.auth_cookie_name.to_ascii_lowercase();
        let csrf_name = self.csrf_cookie_name.to_ascii_lowercase();
        // Browser cookie-name prefixes impose additional attribute requirements.
        let requires_secure = |name: &str| name.starts_with("__secure-")
            || name.starts_with("__host-") || name.starts_with("__http-");
        if !self.cookie_secure && (requires_secure(&auth_name) || requires_secure(&csrf_name)) {
            return Err(ConfigError("Cookie 的 __Secure-/__Host-/__Http- 名称前缀需要 BMCOOKIESECURE=1".into()));
        }
        if csrf_name.starts_with("__http-") || csrf_name.starts_with("__host-http-") {
            return Err(ConfigError("BMCSRFCOOKIE 必须允许前端读取，不能使用 __Http-/__Host-Http- 前缀".into()));
        }
        if self.cookie_samesite == "none" && !self.cookie_secure {
            return Err(ConfigError(
                "BMCOOKIESAMESITE=none 需要 BMCOOKIESECURE=1；浏览器会拒绝明文 HTTP 下的 SameSite=None cookie"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// 通过环境变量初始化时校验初始口令。全新空库的设置码流程独立校验。
    /// 未设置、为默认口令 `admin`、或为已知占位值（P1-17，如旧
    /// env.example 的 CHANGE_ME_STRONG_PASSWORD 照抄未改）一律
    /// 拒绝启动，除非显式 BMINSECURE_DEFAULT_PASSWORD=1（仅本地
    /// 开发）。DB 已有哈希时不调用此校验——改密后的哈希才是事实
    /// 源，旧 env 不再覆盖。
    pub fn validate_initial_password(&self) -> Result<(), ConfigError> {
        if self.insecure_default_password {
            return Ok(());
        }
        if self.ui_pass.is_empty() {
            return Err(ConfigError(
                "拒绝启动：未设置 BMUIPASS。数据库缺少登录配置且不符合首次设置条件，请核对原数据卷。确认需要初始化时，请在环境变量或 BMCONFIG 配置文件中设置非默认强口令。"
                    .to_string(),
            ));
        }
        if is_placeholder_secret(&self.ui_pass) {
            return Err(ConfigError(
                "拒绝启动：BMUIPASS 为已知占位值（模板占位照抄未改等于公开已知口令）。请设置你自己的非默认强口令后重试；仅本地开发可设 BMINSECURE_DEFAULT_PASSWORD=1 放行。"
                    .to_string(),
            ));
        }
        if self.ui_pass.trim() == "admin" {
            return Err(ConfigError(
                "拒绝启动：BMUIPASS 为默认口令 'admin'（admin/admin）。请设置非默认强口令后重试；仅本地开发可设 BMINSECURE_DEFAULT_PASSWORD=1 放行。"
                    .to_string(),
            ));
        }
        if self.ui_pass.trim().is_empty() || self.ui_pass.chars().count() < 8 {
            return Err(ConfigError("拒绝启动：初始 BMUIPASS 至少需要 8 个字符，且不能全为空白。".into()));
        }
        Ok(())
    }

    /// 环境变量优先，但不能静默关闭配置文件已启用的旧库保护。
    fn overlay_env(
        map: &mut HashMap<String, String>,
        env: impl IntoIterator<Item = (String, String)>,
    ) -> Result<(), ConfigError> {
        // 安全开关与密钥类：空环境变量是显式关闭/清除，必须覆盖配置文件，
        // 否则编排里清空想关掉 BMINSECURE_DEFAULT_PASSWORD 等会被静默忽略。
        const EMPTY_ENV_CLEARS: [&str; 4] = [
            "BMINSECURE_DEFAULT_PASSWORD",
            "BMDEVALLOWLOOPBACK",
            "BMPUSHSECRET",
            "BMMETRICS_TOKEN",
        ];
        for (k, v) in env {
            // 其余键的空环境变量（容器/编排常注入 KEY= 空值）视为未设置：不得把
            // 配置文件里的非空设置清空（含 BMREQUIREDB 单调保护）。被保留时告警，
            // 避免运维以为清空已生效。
            if v.trim().is_empty()
                && !EMPTY_ENV_CLEARS.contains(&k.as_str())
                && map.get(&k).is_some_and(|old| !old.trim().is_empty())
            {
                eprintln!(
                    "警告: 环境变量 {k} 为空，已保留 BMCONFIG 配置文件中的非空值；如需改值请显式设置，安全开关/密钥类可用空值关闭"
                );
                continue;
            }
            if k == "BMREQUIREDB" {
                let protected = map.get(&k).is_some_and(|old| {
                    crate::upgrade::require_db(old).unwrap_or(false)
                });
                if protected && !crate::upgrade::require_db(&v).map_err(ConfigError)? {
                    return Err(ConfigError(
                        "BMCONFIG 已启用 BMREQUIREDB，环境变量不能静默关闭升级保护；请核对原卷和两处配置".into(),
                    ));
                }
            }
            map.insert(k, v);
        }
        Ok(())
    }

    /// 真实加载：先读 BMCONFIG 文件（若设置），再以环境变量覆盖。
    pub fn load() -> Result<Self, ConfigError> {
        let mut map = HashMap::new();
        if let Ok(path) = std::env::var("BMCONFIG") {
            if !path.trim().is_empty() {
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| ConfigError(format!("读取 BMCONFIG 配置文件 {path} 失败: {e}")))?;
                map = parse_config_text(&text);
            }
        }
        Self::overlay_env(&mut map, std::env::vars())?;
        Self::from_map(&map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_modes_default_to_open_and_validate_explicit_protection() {
        let mut map = HashMap::new();
        assert!(!Config::from_map(&map).unwrap().setup_code_required);
        assert!(!Config::from_map(&map).unwrap().setup_lan_only);
        assert!(!Config::from_map(&map).unwrap().setup_explicit_open);
        map.insert("BMSETUPMODE".into(), " ".into());
        assert!(!Config::from_map(&map).unwrap().setup_explicit_open);
        map.insert("BMSETUPMODE".into(), "open".into());
        assert!(Config::from_map(&map).unwrap().setup_explicit_open);
        map.insert("BMSETUPMODE".into(), "lan".into());
        assert!(Config::from_map(&map).unwrap().setup_lan_only);
        map.insert("BMSETUPMODE".into(), "code".into());
        assert!(Config::from_map(&map).unwrap().setup_code_required);
        map.insert("BMSETUPMODE".into(), "unknown".into());
        assert!(Config::from_map(&map).is_err());
    }

    #[test]
    fn explicit_env_cannot_weaken_file_upgrade_guard() {
        let mut map = parse_config_text("BMREQUIREDB=yes");
        assert!(Config::overlay_env(&mut map, [("BMREQUIREDB".into(), "0".into())]).is_err());
        Config::overlay_env(&mut map, [("BMREQUIREDB".into(), "1".into())]).unwrap();
        assert!(Config::from_map(&map).unwrap().require_existing_db);
    }

    #[test]
    fn empty_env_does_not_override_non_empty_file_settings() {
        let mut map = parse_config_text("BMSETUPMODE=code\nBMUIPASS=Str0ng!pass\nBMREQUIREDB=1");
        Config::overlay_env(
            &mut map,
            [
                ("BMSETUPMODE".into(), String::new()),
                ("BMUIPASS".into(), "   ".into()),
                ("BMREQUIREDB".into(), String::new()),
            ],
        )
        .unwrap();
        let cfg = Config::from_map(&map).unwrap();
        assert!(cfg.setup_code_required);
        assert_eq!(cfg.ui_pass, "Str0ng!pass");
        assert!(cfg.require_existing_db, "空 BMREQUIREDB 不得降级文件里的 1");
        // 文件无该键时，空环境变量仍照常写入（行为不变）。
        let mut empty = HashMap::new();
        Config::overlay_env(&mut empty, [("BMSETUPMODE".into(), String::new())]).unwrap();
        assert_eq!(empty.get("BMSETUPMODE").map(String::as_str), Some(""));
        assert!(!Config::from_map(&empty).unwrap().setup_code_required);
    }

    #[test]
    fn empty_env_clears_security_switches_and_secrets_from_file() {
        // P2-1 回归：安全开关/密钥类空 env 必须能关掉配置文件里的值。
        let mut map = parse_config_text(
            "BMINSECURE_DEFAULT_PASSWORD=1\nBMDEVALLOWLOOPBACK=1\nBMPUSHSECRET=old-push-secret-value-0123456789\nBMMETRICS_TOKEN=old-metrics-token-value-0123456789",
        );
        Config::overlay_env(
            &mut map,
            [
                ("BMINSECURE_DEFAULT_PASSWORD".into(), String::new()),
                ("BMDEVALLOWLOOPBACK".into(), "  ".into()),
                ("BMPUSHSECRET".into(), String::new()),
                ("BMMETRICS_TOKEN".into(), String::new()),
            ],
        )
        .unwrap();
        let cfg = Config::from_map(&map).unwrap();
        assert!(!cfg.insecure_default_password);
        assert!(!cfg.dev_allow_loopback);
        assert!(cfg.push_secret.is_empty());
        assert!(cfg.metrics_token.is_empty());
    }

    #[test]
    fn initial_environment_password_matches_setup_minimum() {
        for (pass, valid) in [
            ("1", false),
            ("        ", false),
            ("  admin  ", false),
            ("八字强口令测试用", true),
        ] {
            let map = HashMap::from([("BMUIPASS".into(), pass.into())]);
            assert_eq!(Config::from_map(&map).unwrap().validate_initial_password().is_ok(), valid);
        }
    }

    #[test]
    fn nas_settings_work_in_config_file_and_reject_typos_in_guard() {
        let mut values = parse_config_text("BMREQUIREDB=1\nBMSCANCIDR=192.168.31.0/24");
        let cfg = Config::from_map(&values).unwrap();
        assert!(cfg.require_existing_db);
        assert_eq!(cfg.scan_cidr, "192.168.31.0/24");
        values.insert("BMREQUIREDB".into(), "tru".into());
        assert!(Config::from_map(&values).is_err());
    }

    fn cfg_with(pass: &str) -> Config {
        let mut map = HashMap::new();
        map.insert("BMUIPASS".to_string(), pass.to_string());
        Config::from_map(&map).expect("from_map 应成功（口令校验在 validate_initial_password）")
    }

    #[test]
    fn panel_username_and_retention_bounds() {
        let mut map = HashMap::from([("BMUIUSER".to_string(), "  操作员  ".to_string())]);
        assert_eq!(Config::from_map(&map).unwrap().ui_user, "操作员");
        for days in [0, 1, 3650] {
            map.insert("BMPUSHRETENTIONDAYS".into(), days.to_string());
            assert_eq!(Config::from_map(&map).unwrap().push_retention_days, days);
        }
        for days in ["-1", "3651", "1.5"] {
            map.insert("BMPUSHRETENTIONDAYS".into(), days.into());
            assert!(Config::from_map(&map).is_err());
        }
        map.remove("BMPUSHRETENTIONDAYS");
        map.insert("BMUIUSER".into(), "  ".into());
        assert_eq!(Config::from_map(&map).unwrap().ui_user, "admin");
    }

    #[test]
    fn panel_empty_settings_and_nonpersistent_databases() {
        let mut map = HashMap::new();
        for key in ["SERVER_PORT", "BMPORT", "BMTOKENTTL", "BMCTRLTIMEOUTMS", "BMUIUSER"] {
            map.insert(key.into(), String::new());
        }
        let c = Config::from_map(&map).unwrap();
        assert_eq!((c.port, c.token_ttl_seconds, c.ctrl_timeout_ms), (8000, 7200, 8000));
        assert_eq!(c.ui_user, "admin");
        map.insert("BMPORT".into(), "18080".into());
        assert_eq!(Config::from_map(&map).unwrap().port, 18080);
        for path in ["", "  ", ":memory:", "file::memory:", "file:foo?mode=memory"] {
            map.insert("BMDB".into(), path.into());
            assert!(Config::from_map(&map).unwrap_err().to_string().contains("BMDB"));
        }
        map.insert("BMDB".into(), "/data/green mail.db".into());
        assert_eq!(Config::from_map(&map).unwrap().db_path, PathBuf::from("/data/green mail.db"));
    }

    #[test]
    fn cookie_names_must_be_distinct_http_tokens() {
        let mut map = HashMap::new();
        for key in ["BMAUTHCOOKIE", "BMCSRFCOOKIE"] {
            for value in ["", "bad cookie", "name=value", "name;value", "中文", "name\nvalue", "name:value"] {
                map.insert(key.into(), value.into());
                assert!(Config::from_map(&map).is_err(), "{key}: {value:?}");
            }
            map.remove(key);
        }
        map.insert("BMAUTHCOOKIE".into(), "board_mgr_csrf".into());
        assert!(Config::from_map(&map).is_err());
        map.insert("BMCSRFCOOKIE".into(), "csrf.+_fixture".into());
        assert_eq!(Config::from_map(&map).unwrap().csrf_cookie_name, "csrf.+_fixture");
        map.insert("BMCSRFCOOKIE".into(), "__Host-csrf".into());
        assert!(Config::from_map(&map).is_err());
        map.insert("BMCOOKIESECURE".into(), "1".into());
        assert!(Config::from_map(&map).is_ok());
        map.insert("BMCSRFCOOKIE".into(), "__Http-csrf".into());
        assert!(Config::from_map(&map).is_err());
    }

    #[test]
    fn port_range_and_precedence() {
        let mut map = HashMap::new();
        assert_eq!(Config::from_map(&map).unwrap().port, 8000);
        map.insert("BMPORT".to_string(), "0".to_string());
        assert!(Config::from_map(&map).is_err());
        for port in ["0", "65536", "-1", "abc", "+18080", " 18080", ""] {
            map.insert("SERVER_PORT".to_string(), port.to_string());
            assert!(Config::from_map(&map).is_err());
        }
        for port in [1u16, 18080, 65535] {
            map.insert("SERVER_PORT".to_string(), port.to_string());
            assert_eq!(Config::from_map(&map).unwrap().port, port);
        }
    }

    #[test]
    fn placeholder_password_rejected() {
        // P1-17：旧 env.example 占位照抄、大小写/分隔符变体、
        // README 模板形态都必须拒绝。
        for pass in [
            "CHANGE_ME_STRONG_PASSWORD",
            "change_me_strong_password",
            "Change-Me-Strong-Password",
            "CHANGE_ME",
            "changeme",
            "<强口令>",
            "{{UIPASS}}",
            "${BMUIPASS}",
            "your_strong_password",
        ] {
            let cfg = cfg_with(pass);
            assert!(
                cfg.validate_initial_password().is_err(),
                "占位口令应被拒绝: {pass}"
            );
        }
    }

    #[test]
    fn empty_and_admin_still_rejected() {
        assert!(cfg_with("").validate_initial_password().is_err());
        assert!(cfg_with("admin").validate_initial_password().is_err());
    }

    #[test]
    fn real_passwords_accepted() {
        // 含占位词子串但非等值的真口令不得误杀。
        for pass in ["Str0ng!pass", "ChangeMe!2026#x", "a$b\"';rm -rf / #&| `id`"] {
            assert!(
                cfg_with(pass).validate_initial_password().is_ok(),
                "真口令应放行: {pass}"
            );
        }
    }

    #[test]
    fn placeholder_push_and_metrics_secret_rejected() {
        for key in ["BMPUSHSECRET", "BMMETRICS_TOKEN"] {
            let mut map = HashMap::new();
            map.insert("BMUIPASS".to_string(), "Str0ng!pass".to_string());
            map.insert(key.to_string(), "CHANGE_ME_STRONG_PASSWORD".to_string());
            assert!(Config::from_map(&map).is_err(), "{key} 占位应拒绝");
            // 空值 = 禁用，合法。
            map.insert(key.to_string(), String::new());
            assert!(Config::from_map(&map).is_ok(), "{key} 空值应放行");
        }
    }

    #[test]
    fn insecure_dev_flag_bypasses_placeholder() {
        let mut map = HashMap::new();
        map.insert(
            "BMUIPASS".to_string(),
            "CHANGE_ME_STRONG_PASSWORD".to_string(),
        );
        map.insert("BMINSECURE_DEFAULT_PASSWORD".to_string(), "1".to_string());
        let cfg = Config::from_map(&map).expect("dev 放行开关下 from_map 应成功");
        assert!(cfg.validate_initial_password().is_ok());
    }
}
