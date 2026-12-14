//! 独立假设备 binary：env MOCK_PORT/MOCK_USER/MOCK_PASS/MOCK_TOKEN，打印监听地址后常驻。
//! 用法：MOCK_PORT=18080 cargo run --bin mock-device
//! 注意：仅测试替身，应答形态为 mock 假设，未真机验证。
use lvyou_smsweb_rust::mock_device::{spawn_mock_on, MockConfig};
use std::net::SocketAddr;

#[tokio::main]
async fn main() {
    let port: u16 = std::env::var("MOCK_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(18080);
    let cfg = MockConfig {
        user: std::env::var("MOCK_USER").unwrap_or_else(|_| "admin".into()),
        password: std::env::var("MOCK_PASS").unwrap_or_else(|_| "mock-pass".into()),
        token: std::env::var("MOCK_TOKEN").unwrap_or_else(|_| "mock-token".into()),
        ..MockConfig::default()
    };
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let (local, handle) = spawn_mock_on(cfg, addr).await;
    // 冒烟注入（可选）：MOCK_FAIL_ENDPOINT=sendsms 下一次该端点业务失败；
    // MOCK_POLLUTE_CONFIG=1 配置写后首次回读污染（测自动回滚）。
    if let Ok(ep) = std::env::var("MOCK_FAIL_ENDPOINT") {
        if !ep.is_empty() {
            handle.fail_next_endpoint(&ep);
        }
    }
    if std::env::var("MOCK_POLLUTE_CONFIG").as_deref() == Ok("1") {
        handle.pollute_next_config_readback();
    }
    println!("mock-device listening on http://{local}");
    // 常驻直到进程被终止
    std::future::pending::<()>().await;
}
