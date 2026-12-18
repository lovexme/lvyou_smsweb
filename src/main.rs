//! 入口：单进程双监听（0.0.0.0 + [::]），替代原版双 uvicorn 进程。
//! IPv6 监听失败时降级为仅 IPv4 并告警（原版双进程任一退出全停）。

use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::{build_app, AppState};
use std::net::SocketAddr;
use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    let config = match Config::load() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("配置错误: {e}");
            return ExitCode::FAILURE;
        }
    };
    if config.insecure_default_password {
        eprintln!(
            "警告: BMINSECURE_DEFAULT_PASSWORD=1 已放行默认口令，仅限本地开发，禁止内网/公网部署"
        );
    }
    let port = config.port;
    // 先占用必需的 IPv4 端口，避免端口冲突时触发数据库初始化、迁移或后台任务。
    let v4_addr = SocketAddr::from(([0, 0, 0, 0], port));
    let v4 = match tokio::net::TcpListener::bind(v4_addr).await {
        Ok(l) => l,
        Err(e) => {
            let hint = match e.kind() {
                std::io::ErrorKind::AddrInUse => "端口已被占用，请检查重复实例或更改 SERVER_PORT",
                std::io::ErrorKind::PermissionDenied => {
                    "无权绑定该端口，请尝试大于 1024 的 SERVER_PORT"
                }
                _ => "请检查 SERVER_PORT 和宿主机网络配置",
            };
            eprintln!("监听 {v4_addr} 失败: {e}。{hint}");
            return ExitCode::FAILURE;
        }
    };
    let state = match AppState::new(config) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("启动失败: {e}");
            return ExitCode::FAILURE;
        }
    };
    lvyou_smsweb_rust::operations::start(state.clone());
    lvyou_smsweb_rust::snapshots::start(state.clone());
    lvyou_smsweb_rust::start_retention(state.clone());
    // v5.4.1：后台定时探活（设备是被动 HTTP 服务，不探活则 lastSeen 不更新，
    // 超过 BMHEARTBEATWINDOWSECS 后全部误判离线）。
    lvyou_smsweb_rust::probe::start(state.clone(), state.config.probe_interval_secs);
    let app = build_app(state);

    println!("listening on http://0.0.0.0:{port} (IPv4)");
    let app_v4 = app.clone();
    let serve_v4 = tokio::spawn(async move {
        axum::serve(
            v4,
            app_v4.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
    });

    let v6_addr: SocketAddr = format!("[::]:{port}").parse().expect("static addr");
    // 必须设 IPV6_V6ONLY，否则 [::] dual-stack socket 覆盖 IPv4 与 0.0.0.0 冲突。
    let v6_listener = (|| -> std::io::Result<tokio::net::TcpListener> {
        let socket = socket2::Socket::new(
            socket2::Domain::IPV6,
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        )?;
        socket.set_only_v6(true)?;
        socket.set_reuse_address(true)?;
        socket.bind(&v6_addr.into())?;
        socket.listen(1024)?;
        socket.set_nonblocking(true)?;
        tokio::net::TcpListener::from_std(socket.into())
    })();
    let serve_v6 = match v6_listener {
        Ok(v6) => {
            println!("listening on http://[::]:{port} (IPv6)");
            Some(tokio::spawn(async move {
                axum::serve(v6, app.into_make_service_with_connect_info::<SocketAddr>()).await
            }))
        }
        Err(e) => {
            eprintln!("警告: IPv6 监听 {v6_addr} 失败，降级仅 IPv4: {e}");
            None
        }
    };

    tokio::select! {
        r = serve_v4 => {
            eprintln!("IPv4 服务退出: {:?}", r);
            ExitCode::FAILURE
        }
        r = async {
            match serve_v6 {
                Some(h) => h.await,
                None => std::future::pending().await,
            }
        } => {
            eprintln!("IPv6 服务退出: {:?}", r);
            ExitCode::FAILURE
        }
        _ = tokio::signal::ctrl_c() => {
            println!("收到 Ctrl-C，退出");
            ExitCode::SUCCESS
        }
    }
}
