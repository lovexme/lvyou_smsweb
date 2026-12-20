//! Audit 5.5.8 C 路回归测试：资源上限、SSRF 重定向边界。
//! 注：CtrlClient.tokens 为私有字段，且集成测试编译库时不启用 #[cfg(test)]，
//! tokens Mutex 毒化恢复由 src/ctrl.rs 内单元测试 `tokens_poisoned_mutex_recovers` 覆盖。

use axum::{
    body::{to_bytes, Body},
    extract::Request,
    http::{header, Method, StatusCode},
    routing::{get, post},
    Json, Router,
};
use lvyou_smsweb_rust::{
    config::Config,
    ctrl::{CtrlClient, CtrlError, DeviceTarget},
    jobs, AppState,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tower::ServiceExt;

#[tokio::test]
async fn jobs_middleware_rejects_oversized_response_over_2mib() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "audit-558-c-jobs-{}-{nanos}.sqlite",
        std::process::id()
    ));
    let cfg = Config::from_map(&HashMap::from([
        ("BMDB".into(), path.display().to_string()),
        ("BMUIPASS".into(), "mock-only-audit-558-c".into()),
    ]))
    .unwrap();
    let st = AppState::new(cfg).unwrap();

    let app = jobs::router()
        .route(
            "/api/devices/batch/config/write",
            post(|| async {
                let big = vec![b'a'; 2 * 1024 * 1024 + 1024];
                (StatusCode::OK, Body::from(big))
            }),
        )
        .route(
            "/api/devices/batch/restart",
            post(|| async { Json(json!({"results":[{"id":1,"ok":true}]})) }),
        )
        .layer(axum::middleware::from_fn_with_state(
            st.clone(),
            jobs::record,
        ))
        .with_state(st);

    // 超 2 MiB 响应被 jobs 中间件截断并返回 500，不会全量透传
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/devices/batch/config/write")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"device_ids":[1]}"#))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body = to_bytes(res.into_body(), 16 * 1024).await.unwrap();
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains("任务返回中断，请核查设备"),
        "unexpected error body: {text}"
    );

    // 正常小响应仍可正常通过并记录
    let ok_req = Request::builder()
        .method(Method::POST)
        .uri("/api/devices/batch/restart")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"device_ids":[1]}"#))
        .unwrap();
    let ok_res = app.clone().oneshot(ok_req).await.unwrap();
    assert_eq!(ok_res.status(), StatusCode::OK);
    let ok_body: Value =
        serde_json::from_slice(&to_bytes(ok_res.into_body(), 16 * 1024).await.unwrap()).unwrap();
    assert_eq!(ok_body["results"][0]["ok"], json!(true));

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn ctrl_client_disables_redirects() {
    let followed = Arc::new(AtomicBool::new(false));
    let followed_clone = Arc::clone(&followed);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind failed");
    let addr = listener.local_addr().unwrap();
    let redirect_location = format!("http://{addr}/redirected");

    let app = Router::new()
        .route(
            "/ctrl",
            get(move || {
                let loc = redirect_location.clone();
                async move { (StatusCode::FOUND, [(header::LOCATION, loc)], "redirect") }
            }),
        )
        .route(
            "/redirected",
            get(move || {
                let flag = Arc::clone(&followed_clone);
                async move {
                    flag.store(true, Ordering::SeqCst);
                    (StatusCode::OK, r#"{"code":0,"val":"ok"}"#)
                }
            }),
        );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = CtrlClient::new(Duration::from_secs(3), true);
    let target = DeviceTarget {
        base_url: format!("http://{addr}"),
        user: "admin".into(),
        password: "mock-pass".into(),
        token: Some("mock-token".into()),
    };
    let err = client
        .call(&target, "ping", &[])
        .await
        .expect_err("302 redirect must not be followed");
    assert!(
        matches!(err, CtrlError::Http { status: 302, .. }),
        "expected Http 302, got {err:?}"
    );
    assert!(
        !followed.load(Ordering::SeqCst),
        "redirect target must never be requested"
    );
}
