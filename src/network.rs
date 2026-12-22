//! 登录后的 NAS 自检与设备扫描共用同一份 IPv4 选段逻辑。
//! 不信任 Host / 转发头，不读取 Docker socket，也不发起设备探测。
use crate::{scan_routes::private_scan_cidr, upgrade, AppState};
use serde::Serialize;
use serde_json::{json, Value};
use std::{fs, io::Write, net::Ipv4Addr, path::Path, process::Command, sync::OnceLock};

static IPV6_LISTENING: OnceLock<bool> = OnceLock::new();

pub fn set_ipv6_listening(enabled: bool) {
    let _ = IPV6_LISTENING.set(enabled);
}

pub(crate) fn containerized() -> bool {
    std::env::var("BMCONTAINER").as_deref() == Ok("1")
        || Path::new("/.dockerenv").exists()
        || Path::new("/run/.containerenv").exists()
}

#[derive(Serialize)]
struct Interface {
    name: String,
    address: Ipv4Addr,
    cidr: String,
    #[serde(rename = "virtual")]
    excluded: bool,
}

#[derive(Serialize)]
struct Choice {
    cidr: String,
    source: String,
}

#[derive(Serialize)]
struct Network {
    mode: &'static str,
    interfaces: Vec<Interface>,
    choices: Vec<Choice>,
    warning: String,
    automatic: Option<String>,
}

fn docker_link(name: &str) -> bool {
    name.starts_with("docker")
        || name.strip_prefix("br-").is_some_and(|suffix| {
            suffix.len() == 12 && suffix.bytes().all(|c| c.is_ascii_hexdigit())
        })
}

// Linux NAS 也常用 br0、bond、VLAN 承载真实局域网，不能将所有桥或 172.* 一律排除。
fn excluded_link(name: &str, kind: &str, link: &Value, container: bool) -> bool {
    docker_link(name)
        || [
            "veth",
            "cni",
            "virbr",
            "podman",
            "tailscale",
            "tun",
            "wg",
            "flannel",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || matches!(
            kind,
            "veth" | "dummy" | "wireguard" | "tun" | "vxlan" | "ipip"
        )
        || (container
            && kind.is_empty()
            && (link["link_netnsid"].is_number()
                || link["ifname"].as_str().is_some_and(|s| s.contains("@if"))))
}

fn subnet(ip: Ipv4Addr, prefix: u32) -> String {
    let net = Ipv4Addr::from(u32::from(ip) & (u32::MAX << (32 - prefix)));
    format!("{net}/{prefix}")
}

fn analyze(links: &[Value], container: bool, setting: &str) -> Network {
    let mut interfaces = Vec::new();
    let mut choices: Vec<Choice> = Vec::new();
    let mut host_link = false;
    let mut endpoint = false;
    let mut narrowed = false;
    for link in links {
        let Some(raw) = link["ifname"].as_str() else {
            continue;
        };
        let name = raw.split('@').next().unwrap_or_default();
        if name.is_empty() || name == "lo" || name.contains('/') || name == "." || name == ".." {
            continue;
        }
        let kind = link["linkinfo"]["info_kind"].as_str().unwrap_or_default();
        let excluded = excluded_link(name, kind, link, container);
        host_link |= docker_link(name)
            || (!excluded
                && (link["physical"].as_bool() == Some(true) || matches!(kind, "bridge" | "bond")));
        for addr in link["addr_info"].as_array().into_iter().flatten() {
            if addr["family"] != "inet" || addr["scope"] == "host" {
                continue;
            }
            let Some(ip) = addr["local"]
                .as_str()
                .and_then(|s| s.parse::<Ipv4Addr>().ok())
            else {
                continue;
            };
            let Some(prefix @ 1..=32) = addr["prefixlen"].as_u64() else {
                continue;
            };
            if !ip.is_private() {
                continue;
            }
            let prefix = prefix as u32;
            let cidr = subnet(ip, prefix);
            let nic = Interface {
                name: name.into(),
                address: ip,
                cidr,
                excluded,
            };
            if !excluded {
                // 大网段只推荐设备所在 /24，绝不截取整个 /16 的前 1024 个地址。
                let proposed = if prefix < 22 {
                    narrowed = true;
                    subnet(ip, 24)
                } else {
                    nic.cidr.clone()
                };
                if let Ok(cidr) = private_scan_cidr(&proposed) {
                    if !choices.iter().any(|c| c.cidr == cidr) {
                        choices.push(Choice {
                            cidr,
                            source: name.into(),
                        });
                    }
                }
            } else if kind == "veth" || raw.contains("@if") || link["link_netnsid"].is_number() {
                endpoint = true;
            }
            interfaces.push(nic);
        }
    }
    let mode = if container && host_link {
        "likely_host"
    } else if container && endpoint && choices.is_empty() {
        "likely_bridge"
    } else {
        "unknown"
    };
    let mut warning = String::new();
    let automatic = if !setting.trim().is_empty() {
        match private_scan_cidr(setting.trim()) {
            Ok(cidr) => {
                choices.retain(|c| c.cidr != cidr);
                choices.insert(
                    0,
                    Choice {
                        cidr: cidr.clone(),
                        source: "BMSCANCIDR".into(),
                    },
                );
                Some(cidr)
            }
            Err(_) => {
                warning =
                    "BMSCANCIDR 无效，请填写单台私有 IPv4 或至多 1024 个地址的私网网段。".into();
                None
            }
        }
    } else if choices.is_empty() {
        warning = "未识别到可用的局域网段。请指定板子的内网 IPv4 或网段，或在 NAS 核对 Host 设置。"
            .into();
        None
    } else if choices.len() > 1 {
        warning = "检测到多个内网段，请先选择板子所在的网段。".into();
        None
    } else if container && mode == "unknown" {
        warning = "无法确认容器与宿主机是否共用网络，请手动核对板子所在网段。".into();
        None
    } else {
        if narrowed {
            warning = "网卡范围较大，仅建议本机地址所在的 /24。请核对板子所在网段。".into();
        }
        Some(choices[0].cidr.clone())
    };
    Network {
        mode,
        interfaces,
        choices,
        warning,
        automatic,
    }
}

fn discover(setting: &str) -> Network {
    // 仅读取本地网卡。iproute2 在官方镜像内，系统缺少该工具时仍支持手动选择。
    let mut links: Vec<Value> = Command::new("ip")
        .args(["-j", "-d", "addr", "show", "up"])
        .output()
        .ok()
        .filter(|r| r.status.success())
        .and_then(|r| serde_json::from_slice(&r.stdout).ok())
        .unwrap_or_default();
    for link in &mut links {
        let Some(name) = link["ifname"].as_str() else {
            continue;
        };
        if !name.contains('/') && name != ".." && name != "." && !name.is_empty() {
            link["physical"] = json!(Path::new("/sys/class/net")
                .join(name)
                .join("device")
                .exists());
        }
    }
    analyze(&links, containerized(), setting)
}

pub(crate) fn default_scan_target(setting: &str) -> Result<String, String> {
    let info = discover(setting);
    info.automatic.ok_or(info.warning)
}

// 只报告独立挂载的迹象。无法通过 mountinfo 判断卷名是否正确或更新时是否会复用。
fn has_directory_mount(dir: &Path, mountinfo: &str) -> bool {
    mountinfo
        .lines()
        .filter_map(|line| {
            let (fields, fs) = line.split_once(" - ")?;
            let path = fields
                .split_whitespace()
                .nth(4)?
                .replace("\\040", " ")
                .replace("\\011", "\t")
                .replace("\\134", "\\");
            let mount = Path::new(&path);
            if !dir.starts_with(mount) {
                return None;
            }
            let kind = fs.split_whitespace().next()?;
            Some((
                mount.components().count(),
                mount != Path::new("/")
                    && !matches!(kind, "tmpfs" | "ramfs" | "overlay" | "squashfs"),
            ))
        })
        .max_by_key(|p| p.0)
        .is_some_and(|p| p.1)
}

fn directory_writable(dir: &Path) -> bool {
    let Ok(token) = crate::auth::new_token() else {
        return false;
    };
    let probe = dir.join(format!(".lvyou-write-{token}"));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let Ok(mut file) = options.open(&probe) else {
        return false;
    };
    let wrote = file.write_all(b"1").is_ok();
    drop(file);
    fs::remove_file(probe).is_ok() && wrote
}

// BEGIN IMMEDIATE checks SQLite's write transaction capability independently
// of the sibling-file test. Contention is not evidence of a read-only database.
fn sqlite_writable(conn: &rusqlite::Connection) -> Option<bool> {
    if conn.is_readonly(rusqlite::DatabaseName::Main).ok()? {
        return Some(false);
    }
    if !conn.is_autocommit() {
        return None;
    }
    let old_ms: u64 = conn.query_row("PRAGMA busy_timeout", [], |r| r.get(0)).ok()?;
    conn.busy_timeout(std::time::Duration::from_millis(75)).ok()?;
    let result = match rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate) {
        Ok(tx) => tx.rollback().ok().map(|_| true),
        Err(rusqlite::Error::SqliteFailure(error, _))
            if matches!(error.code, rusqlite::ErrorCode::ReadOnly | rusqlite::ErrorCode::PermissionDenied) =>
        {
            Some(false)
        }
        Err(_) => None,
    };
    conn.busy_timeout(std::time::Duration::from_millis(old_ms)).ok()?;
    result
}

fn callback_hint(mode: &str, container: bool, port: u16) -> String {
    if mode == "likely_host" || !container {
        format!("如需设备回传，请核对板子能否访问 NAS 内网地址和监听端口 {port}。")
    } else if mode == "likely_bridge" {
        format!("容器监听端口为 {port}。桥接时，请在板子上填写可访问的 NAS 内网地址和宿主机映射端口。")
    } else {
        format!("容器监听端口为 {port}，尚未识别实际网络模式。设备回传应使用可访问的 NAS 内网地址；Host 使用监听端口，Bridge 使用宿主机映射端口。")
    }
}

pub(crate) fn report(state: &AppState) -> Value {
    let net = discover(&state.config.scan_cidr);
    let db = &state.config.db_path;
    let container = containerized();
    let path = fs::canonicalize(db).ok();
    let dir = path.as_deref().and_then(Path::parent);
    let mount = if !container {
        "not_applicable"
    } else if dir.is_some_and(|d| {
        fs::read_to_string("/proc/self/mountinfo").is_ok_and(|s| has_directory_mount(d, &s))
    }) {
        "detected"
    } else {
        "unconfirmed"
    };
    let writable = sqlite_writable(&state.db.lock_conn());
    let require = state.config.require_existing_db;
    let callback = callback_hint(net.mode, container, state.config.port);
    json!({
        "ok": true,
        "port": state.config.port,
        "container": container,
        "networkMode": std::env::var("BMNETWORKMODE").ok().filter(|s| matches!(s.as_str(), "host"|"bridge")),
        "arch": std::env::consts::ARCH,
        "uptime_seconds": state.started.elapsed().as_secs(),
        "network": net,
        "checks": {
            "dbWritable": writable,
            "directoryWritable": dir.map(directory_writable),
            "mount": mount,
            "requireExistingDb": require,
            "ipv6Listening": IPV6_LISTENING.get(),
            "upgradeBackup": upgrade::has_upgrade_backup(db),
            "callbackHint": callback
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nic(name: &str, kind: &str, ip: &str, prefix: u8) -> Value {
        json!({"ifname":name,"linkinfo":{"info_kind":kind},"addr_info":[
            {"family":"inet","scope":"global","local":ip,"prefixlen":prefix}
        ]})
    }

    #[test]
    fn bridge_requires_explicit_private_range() {
        let links = [nic("eth0", "veth", "172.17.0.2", 16)];
        let auto = analyze(&links, true, "");
        assert_eq!(auto.mode, "likely_bridge");
        assert!(auto.automatic.is_none() && auto.choices.is_empty());
        let explicit = analyze(&links, true, "192.168.31.10/24");
        assert_eq!(explicit.automatic.as_deref(), Some("192.168.31.0/24"));
        assert_eq!(explicit.choices[0].source, "BMSCANCIDR");
        for bad in ["10.0.0.0/8", "127.0.0.1", "8.8.8.8", "fc00::1", "bad"] {
            let r = analyze(&links, true, bad);
            assert!(r.automatic.is_none() && r.warning.contains("BMSCANCIDR"));
        }
    }

    #[test]
    fn host_keeps_real_lan_and_avoids_docker_bridges() {
        let mut links = vec![
            nic("docker0", "bridge", "172.17.0.1", 16),
            nic("br-1234abcdef12", "bridge", "172.18.0.1", 16),
            nic("br0", "bridge", "172.19.44.8", 16),
            nic("eth0", "", "8.8.8.8", 24),
        ];
        let host = analyze(&links, true, "");
        assert_eq!(host.mode, "likely_host");
        assert_eq!(host.automatic.as_deref(), Some("172.19.44.0/24"));
        assert_eq!(host.choices.len(), 1);
        assert_eq!(host.interfaces.len(), 3);
        links.push(nic("bond0", "bond", "10.4.6.10", 23));
        let multi = analyze(&links, true, "");
        assert!(multi.automatic.is_none());
        assert_eq!(multi.choices.len(), 2);
        assert_eq!(multi.choices[1].cidr, "10.4.6.0/23");
        let explicit = analyze(&links, true, "10.4.6.0/23");
        assert_eq!(explicit.choices.len(), 2);
        assert_eq!(explicit.automatic.as_deref(), Some("10.4.6.0/23"));
    }

    #[test]
    fn unknown_is_not_host_and_missing_tools_never_guess_a_default() {
        let candidate = nic("eth0", "", "192.168.20.1", 24);
        let unknown = analyze(std::slice::from_ref(&candidate), true, "");
        assert_eq!(unknown.mode, "unknown");
        assert!(unknown.automatic.is_none());
        let native = analyze(&[candidate], false, "");
        assert_eq!(native.automatic.as_deref(), Some("192.168.20.0/24"));
        assert!(analyze(&[], false, "").automatic.is_none());
        assert_eq!(
            analyze(&[], true, "192.168.8.32").automatic.as_deref(),
            Some("192.168.8.32/32")
        );
        let peer = nic("eth0@if8", "", "10.0.0.2", 24);
        assert_eq!(analyze(&[peer], true, "").mode, "likely_bridge");
    }

    #[test]
    fn mount_detection_respects_boundaries_escapes_and_nested_tmpfs() {
        let mounts = "10 1 2:1 / / rw - overlay overlay rw\n\
            11 1 2:2 / /data rw - ext4 disk rw\n\
            12 1 2:3 / /data/tmp rw - tmpfs tmpfs rw\n\
            13 1 2:4 / /my\\040data rw - btrfs disk rw";
        for p in ["/data", "/data/sub", "/my data"] {
            assert!(has_directory_mount(Path::new(p), mounts));
        }
        for p in ["/", "/data2", "/data/tmp/db", "/tmp"] {
            assert!(!has_directory_mount(Path::new(p), mounts));
        }
    }
    #[test]
    fn vlan_is_a_manual_candidate_without_claiming_host_or_bridge() {
        let vlan = nic("eth0.31", "vlan", "192.168.31.8", 24);
        let undecided = analyze(&[vlan.clone()], true, "");
        assert_eq!(undecided.mode, "unknown");
        assert_eq!(undecided.choices[0].cidr, "192.168.31.0/24");
        assert_eq!(undecided.automatic, None);
        assert!(callback_hint(undecided.mode, true, 18080).contains("尚未识别"));
        assert_eq!(
            analyze(&[vlan], true, "192.168.31.25").automatic.as_deref(),
            Some("192.168.31.25/32")
        );
    }

    #[test]
    fn sqlite_write_probe_does_not_create_or_commit_data() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.busy_timeout(std::time::Duration::from_millis(1234)).unwrap();
        assert_eq!(sqlite_writable(&conn), Some(true));
        let restored: u64 = conn.query_row("PRAGMA busy_timeout", [], |r| r.get(0)).unwrap();
        assert_eq!(restored, 1234);
        assert!(conn.is_autocommit());
        let tx = conn.transaction().unwrap();
        assert_eq!(sqlite_writable(&tx), None);
    }
}
