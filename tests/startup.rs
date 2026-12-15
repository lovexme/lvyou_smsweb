//! 端口占用时必须先报监听错误，不能初始化数据库或执行迁移。
use std::net::TcpListener;
use std::process::Command;

#[test]
fn occupied_port_leaves_database_untouched() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let directory = std::env::temp_dir().join(format!("lvyou-bind-{}-{port}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let database = directory.join("test.db");
    let output = Command::new(env!("CARGO_BIN_EXE_lvyou-smsweb-rust"))
        .env_clear()
        .env("SERVER_PORT", port.to_string())
        .env("BMDB", &database)
        .output()
        .unwrap();
    drop(listener);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("端口已被占用"), "{stderr}");
    assert!(!database.exists());
    std::fs::remove_dir(directory).unwrap();
}
