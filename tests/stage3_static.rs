//! 阶段3 C路：静态托管测试（rust-embed 嵌入 + BMSTATIC 外部覆盖、
//! SPA fallback、缓存头/ETag/304、安全头）。
//! 外部目录用例用临时 dist 保证确定性；嵌入用例不设 BMSTATIC，
//! 断言 index 可达（真 dist 或 build.rs 占位页均可）且 assets 未命中 404。

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Method, Request, StatusCode};
use lvyou_smsweb_rust::config::Config;
use lvyou_smsweb_rust::{build_app, AppState};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "lvyou-rust-static-{}-{tag}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

/// BMSTATIC 指向临时 dist（含 index + hash asset + favicon）。
fn external_app() -> axum::Router {
    let dir = temp_dir("ext");
    let dist = dir.join("dist");
    std::fs::create_dir_all(dist.join("assets")).unwrap();
    std::fs::write(
        dist.join("index.html"),
        "<!doctype html><title>ext-index</title>",
    )
    .unwrap();
    std::fs::write(dist.join("assets/index-AbCd1234.js"), "console.log(1)").unwrap();
    std::fs::write(dist.join("assets/plain.js"), "console.log(2)").unwrap();
    std::fs::write(dist.join("favicon.ico"), [0u8, 1, 2]).unwrap();
    std::fs::write(dir.join("secret.txt"), "secret").unwrap();

    let mut map = HashMap::new();
    map.insert(
        "BMDB".to_string(),
        dir.join("data.db").to_string_lossy().to_string(),
    );
    map.insert("BMSTATIC".to_string(), dist.to_string_lossy().to_string());
    map.insert("BMUIPASS".to_string(), "Str0ng!pass".to_string());
    let config = Config::from_map(&map).expect("config");
    build_app(AppState::new(config).expect("state"))
}

/// 未设 BMSTATIC：走嵌入 dist（或占位）。
fn embedded_app() -> axum::Router {
    let dir = temp_dir("emb");
    let mut map = HashMap::new();
    map.insert(
        "BMDB".to_string(),
        dir.join("data.db").to_string_lossy().to_string(),
    );
    map.insert("BMUIPASS".to_string(), "Str0ng!pass".to_string());
    let config = Config::from_map(&map).expect("config");
    // 前提：默认 static_dir，且测试进程 env 未设 BMSTATIC。
    assert!(std::env::var_os("BMSTATIC").is_none());
    build_app(AppState::new(config).expect("state"))
}

fn req(method: Method, uri: &str, accept: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(a) = accept {
        builder = builder.header(header::ACCEPT, a);
    }
    let mut request = builder.body(Body::empty()).expect("request");
    request.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:12345".parse::<SocketAddr>().unwrap(),
    ));
    request
}

async fn send(
    app: &axum::Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, String) {
    let resp = app.clone().oneshot(request).await.expect("oneshot");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, headers, String::from_utf8_lossy(&bytes).to_string())
}

fn header_str<'a>(headers: &'a axum::http::HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

fn assert_security_headers(headers: &axum::http::HeaderMap) {
    assert_eq!(header_str(headers, "x-content-type-options"), "nosniff");
    assert_eq!(header_str(headers, "referrer-policy"), "same-origin");
    assert_eq!(header_str(headers, "x-frame-options"), "DENY");
}

#[tokio::test]
async fn external_spa_fallback_deep_links() {
    let app = external_app();
    for uri in [
        "/",
        "/static",
        "/static/",
        "/static/dashboard",
        "/static/numbers",
        "/dashboard",
    ] {
        let (status, headers, body) = send(&app, req(Method::GET, uri, Some("text/html"))).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert!(body.contains("ext-index"), "{uri} body={body}");
        assert_eq!(header_str(&headers, "cache-control"), "no-cache", "{uri}");
        assert!(!header_str(&headers, "etag").is_empty(), "{uri}");
        assert_security_headers(&headers);
    }
}

#[tokio::test]
async fn external_assets_cache_and_etag_304() {
    let app = external_app();
    let (status, headers, body) = send(
        &app,
        req(Method::GET, "/static/assets/index-AbCd1234.js", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("console.log(1)"));
    assert_eq!(
        header_str(&headers, "cache-control"),
        "public, max-age=31536000, immutable"
    );
    assert!(header_str(&headers, "content-type").contains("javascript"));
    assert_security_headers(&headers);
    let etag = header_str(&headers, "etag").to_string();
    assert!(etag.starts_with('"') && etag.ends_with('"'));

    // If-None-Match 命中 -> 304 空体，仍带 ETag/缓存/安全头。
    let mut r = req(Method::GET, "/static/assets/index-AbCd1234.js", None);
    r.headers_mut()
        .insert(header::IF_NONE_MATCH, etag.parse().unwrap());
    let (status, headers, body) = send(&app, r).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(body.is_empty());
    assert_eq!(header_str(&headers, "etag"), etag);
    assert_security_headers(&headers);

    // 无 hash 的普通静态文件：1h 缓存。
    let (status, headers, _) = send(&app, req(Method::GET, "/static/assets/plain.js", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        header_str(&headers, "cache-control"),
        "public, max-age=3600"
    );

    // HEAD：有头无体，Content-Length 为真实长度。
    let (status, headers, body) = send(
        &app,
        req(Method::HEAD, "/static/assets/index-AbCd1234.js", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.is_empty());
    assert_eq!(header_str(&headers, "content-length"), "14");
}

#[tokio::test]
async fn external_misses_do_not_fallback() {
    let app = external_app();
    // assets 未命中即使 Accept html 也 404，不拿 index 冒充 JS。
    for uri in [
        "/static/assets/missing-AbCd1234.js",
        "/static/nope.css",
        "/missing.png",
    ] {
        let (status, headers, body) = send(&app, req(Method::GET, uri, Some("text/html"))).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        assert!(!body.contains("ext-index"), "{uri}");
        assert_security_headers(&headers);
    }
    // 非 HTML Accept 的未知深链 404。
    let (status, _, body) = send(
        &app,
        req(Method::GET, "/static/dashboard", Some("application/json")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!body.contains("ext-index"));
    // 非 GET/HEAD 未知路径 JSON 404。
    let (status, _, _) = send(&app, req(Method::POST, "/static/dashboard", None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // 目录穿越（含百分号编码）不泄漏 dist 外文件。
    for uri in ["/static/../secret.txt", "/static/%2e%2e/secret.txt"] {
        let (status, _, body) = send(&app, req(Method::GET, uri, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        assert!(!body.contains("secret"), "{uri}");
    }
}

#[tokio::test]
async fn embedded_index_and_asset_miss() {
    let app = embedded_app();
    for uri in ["/", "/static/", "/static/dashboard"] {
        let (status, headers, body) = send(&app, req(Method::GET, uri, Some("text/html"))).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert!(
            header_str(&headers, "content-type").contains("text/html"),
            "{uri}"
        );
        assert_eq!(header_str(&headers, "cache-control"), "no-cache", "{uri}");
        assert!(!body.is_empty(), "{uri}");
        assert_security_headers(&headers);
    }
    let (status, _, _) = send(
        &app,
        req(
            Method::GET,
            "/static/assets/definitely-missing-AbCd1234.js",
            Some("text/html"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn unknown_api_json_404_not_swallowed() {
    let app = external_app();
    // 登录后未知 /api/* 必须是 JSON 404，不回 index。
    let mut login = Request::builder()
        .method(Method::POST)
        .uri("/api/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::json!({"username": "admin", "password": "Str0ng!pass"}).to_string(),
        ))
        .unwrap();
    login.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:12345".parse::<SocketAddr>().unwrap(),
    ));
    let (status, headers, _) = send(&app, login).await;
    assert_eq!(status, StatusCode::OK);
    let auth = headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|c| c.starts_with("board_mgr_auth="))
        .map(|c| c.split(';').next().unwrap().to_string())
        .expect("auth cookie");
    let mut r = req(Method::GET, "/api/definitely-not-exist", Some("text/html"));
    r.headers_mut()
        .insert(header::COOKIE, auth.parse().unwrap());
    let (status, _, body) = send(&app, r).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let v: serde_json::Value = serde_json::from_str(&body).expect("json 404");
    assert!(v.get("detail").is_some(), "body={body}");
    assert!(!body.contains("ext-index"));
}
