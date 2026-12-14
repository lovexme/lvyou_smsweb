//! mock 推送模拟器（v1.2 A路）：向本地接收端 POST 样本推送。
//!
//! 样本字段形态为 AI 文档静态推断，未真机验证；仅供联调接收端
//! 鉴权/去重/心跳/落库，勿当真机协议事实。
//!
//! 环境变量：
//! - MOCK_PUSH_URL：接收端点，默认 http://127.0.0.1:8000/api/push/device
//! （本机联调须服务端 BMDEVALLOWLOOPBACK=1 放行回环来源）
//! - BMPUSHSECRET 或 MOCK_PUSH_SECRET：推送密钥（必填，头携带；
//! 永不打印）
//! - MOCK_PUSH_DEVID：样本 devId，默认 mockdev00001
//! - MOCK_PUSH_TYPES：逗号分隔消息号，默认 501,502,503,601,998,100,401
//! - MOCK_PUSH_PATH_SECRET=1：改用路径密钥形态 /api/push/{secret}
//! （URL 取 MOCK_PUSH_URL 的 origin 部分拼接；有日志风险，仅联调）
//!
//! 用法：BMPUSHSECRET=<secret> cargo run --bin mock-push

use serde_json::{json, Value};

fn sample(msg_type: i64, dev_id: &str, now: i64, uniq: &str) -> Value {
    let base = json!({
    "type": msg_type,
    "devId": dev_id,
    "msgTs": now,
    "slot": 1,
    });
    let mut obj = base.as_object().unwrap().clone();
    let extra = match msg_type {
        501 => json!({
        "phNum": "13800000000",
        "smsBd": "您的验证码是 123456（模拟短信）",
        "smsMD5": format!("mockmd5-{uniq}"),
        "smsTs": now,
        }),
        502 => json!({
        "phNum": "13800000000",
        "content": "外发短信样本",
        "smsSendMr": 42,
        "tid": format!("mock-tid-{uniq}-502"),
        }),
        503 => json!({
        "phNum": "13800000000",
        "smsSt": 0,
        "smsSendMr": 42,
        "tid": format!("mock-tid-{uniq}-503"),
        }),
        601 => json!({
        "phNum": "13900000000",
        "telStartTs": now,
        "tid": format!("mock-tid-{uniq}-601"),
        }),
        998 => json!({ "cnt": 1}),
        100 => json!({ "ssid": "mockwifi", "dbm": 80, "ip": "192.168.1.10"}),
        401 => json!({
        "subType": 1,
        "code": 0,
        "tid": format!("mock-tid-{uniq}-401"),
        }),
        _ => json!({ "note": "mock sample"}),
    };
    if let Value::Object(extra) = extra {
        obj.extend(extra);
    }
    Value::Object(obj)
}

#[tokio::main]
async fn main() {
    let secret = std::env::var("MOCK_PUSH_SECRET")
        .or_else(|_| std::env::var("BMPUSHSECRET"))
        .unwrap_or_default();
    if secret.trim().is_empty() {
        eprintln!("mock-push: 未设置 BMPUSHSECRET/MOCK_PUSH_SECRET，拒绝发送（接收端未配置密钥时为 404 禁用）");
        std::process::exit(2);
    }
    let base_url = std::env::var("MOCK_PUSH_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:8000/api/push/device".to_string());
    let path_secret = std::env::var("MOCK_PUSH_PATH_SECRET").as_deref() == Ok("1");
    let url = if path_secret {
        // 取 origin（scheme://host:port）拼路径密钥形态
        let origin = base_url
            .splitn(4, '/')
            .take(3)
            .collect::<Vec<_>>()
            .join("/");
        format!("{origin}/api/push/{secret}")
    } else {
        base_url
    };
    let dev_id = std::env::var("MOCK_PUSH_DEVID").unwrap_or_else(|_| "mockdev00001".to_string());
    let types: Vec<i64> = std::env::var("MOCK_PUSH_TYPES")
        .unwrap_or_else(|_| "501,502,503,601,998,100,401".to_string())
        .split(',')
        .filter_map(|s| s.trim().parse::<i64>().ok())
        .collect();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let uniq = format!("{now}-{}", std::process::id());
    let client = reqwest::Client::new();
    let mut failed = 0;
    for msg_type in &types {
        let payload = sample(*msg_type, &dev_id, now, &uniq);
        let mut req = client
            .post(&url)
            .header("content-type", "application/json")
            .body(payload.to_string());
        if !path_secret {
            req = req.header("X-Push-Secret", &secret);
        }
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                // 只打印状态与响应体（不含 secret；路径形态 URL 不打印）
                println!("mock-push type={msg_type} -> {status} {body}");
                if !status.is_success() {
                    failed += 1;
                }
            }
            Err(e) => {
                // reqwest 错误可能含 URL（路径形态含 secret），只报类别
                eprintln!(
                    "mock-push type={msg_type} 发送失败: {}",
                    if e.is_connect() {
                        "连接失败（接收端未启动？）"
                    } else if e.is_timeout() {
                        "超时"
                    } else {
                        "请求错误"
                    }
                );
                failed += 1;
            }
        }
    }
    if failed > 0 {
        eprintln!("mock-push: {failed} 条未成功（样本为静态推断，未真机验证）");
        std::process::exit(1);
    }
    println!("mock-push: 全部样本已发送（静态推断样本，未真机验证）");
}
