//! fix2/a P0 传输层缺陷回归测试：
//! 1. ctrl::pct_decode("%中") 与 parse_digest_challenge 多字节 UTF-8 边界不 panic；
//! 2. CtrlClient 对非 asyncesp realm 的 Digest challenge 直接 AuthFailed，不发带凭据的第二次请求；
//! 3. 设备大响应体（>2MiB，含 Content-Length 与 chunked 流式形态）被流式截断并返回错误。

use axum::routing::get;
use axum::Router;
use lvyou_smsweb_rust::ctrl::{
    parse_digest_challenge, pct_decode, read_body, CtrlClient, CtrlError, DeviceTarget,
};
use lvyou_smsweb_rust::mock_device::{spawn_mock, MockConfig};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::time::Duration;

fn target(addr: SocketAddr, token: Option<&str>) -> DeviceTarget {
    DeviceTarget {
        base_url: format!("http://{addr}"),
        user: "admin".into(),
        password: "mock-pass".into(),
        token: token.map(|s| s.to_string()),
    }
}

fn client() -> CtrlClient {
    CtrlClient::new(Duration::from_secs(3), true)
}

#[test]
fn pct_decode_multibyte_utf8_after_percent_no_panic() {
    assert_eq!(pct_decode("%中"), "%中");
    assert_eq!(pct_decode("%1中"), "%1中");
    assert_eq!(pct_decode("%41%中+b%20c"), "A%中 b c");
    assert_eq!(pct_decode("%"), "%");
    assert_eq!(pct_decode("%F"), "%F");
}

#[test]
fn parse_digest_challenge_multibyte_utf8_boundary_no_panic() {
    // 第 6 字节落在多字节中文字符内部，不得触发 UTF-8 切片 panic
    assert!(parse_digest_challenge("a中文中文").is_none());
    assert!(parse_digest_challenge("中文").is_none());
    let ch = parse_digest_challenge("digest realm=\"asyncesp\", nonce=\"n1\"")
        .expect("小写 digest 前缀应可解析");
    assert_eq!(ch.realm, "asyncesp");
    assert_eq!(ch.nonce, "n1");
}

#[tokio::test]
async fn ctrl_rejects_evil_digest_realm_without_second_request() {
    let (addr, handle) = spawn_mock(MockConfig {
        realm: "evil".into(),
        ..MockConfig::default()
    })
    .await;
    let c = client();
    let t = target(addr, None);

    // 1) fetch_token 必须因 realm 不匹配直接 AuthFailed，且 mock 仅收到首次无认证请求
    let err = c.fetch_token(&t).await.unwrap_err();
    assert!(matches!(err, CtrlError::AuthFailed(_)), "err={err:?}");
    assert_eq!(
        handle.requests_snapshot().len(),
        1,
        "realm 不匹配后 fetch_token 不得发起带 Authorization 的第二次请求"
    );

    // 2) call 无缓存 token 时内部触发 fetch_token，同样必须 AuthFailed 且只发 1 次请求
    let err = c.call(&t, "ping", &[]).await.unwrap_err();
    assert!(matches!(err, CtrlError::AuthFailed(_)), "err={err:?}");
    assert_eq!(
        handle.requests_snapshot().len(),
        2,
        "realm 不匹配后 call 不得发起带 Authorization 的第二次请求"
    );
}

#[tokio::test]
async fn oversized_body_with_content_length_rejected() {
    let app = Router::new().route("/ctrl", get(|| async { "a".repeat(3 * 1024 * 1024) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind oversized server");
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 通过 CtrlClient::call 触发 read_body，应返回 Malformed 超上限错误
    let err = client()
        .call(&target(addr, Some("mock-token")), "ping", &[])
        .await
        .unwrap_err();
    assert!(matches!(err, CtrlError::Malformed(_)), "err={err:?}");
    assert!(
        err.to_string().contains("超上限"),
        "错误信息应提示超上限: {err}"
    );

    // 直接单测 pub 的 ctrl::read_body 同样返回超上限错误
    let http = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("build test client");
    let resp = http
        .get(format!("http://{addr}/ctrl"))
        .send()
        .await
        .expect("send oversized request");
    let err = read_body(resp).await.unwrap_err();
    assert!(matches!(err, CtrlError::Malformed(_)), "err={err:?}");
}

#[tokio::test]
async fn oversized_chunked_body_truncated_while_streaming() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind chunked server");
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 512];
            while !req_buf.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        req_buf.extend_from_slice(&tmp[..n]);
                        if req_buf.len() > 8192 {
                            break;
                        }
                    }
                }
            }
            let header = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\n\r\n";
            if stream.write_all(header).is_err() {
                return;
            }
            // 无 Content-Length，按 64KiB 分块流式写出 3MiB；客户端超 2MiB 断连后提前退出
            let chunk_data = vec![b'x'; 64 * 1024];
            let chunk_head = format!("{:x}\r\n", chunk_data.len());
            for _ in 0..48 {
                if stream.write_all(chunk_head.as_bytes()).is_err()
                    || stream.write_all(&chunk_data).is_err()
                    || stream.write_all(b"\r\n").is_err()
                {
                    return;
                }
            }
            let _ = stream.write_all(b"0\r\n\r\n");
        }
    });

    let err = client()
        .call(&target(addr, Some("mock-token")), "ping", &[])
        .await
        .unwrap_err();
    assert!(matches!(err, CtrlError::Malformed(_)), "err={err:?}");
    assert!(
        err.to_string().contains("超上限"),
        "流式超上限应返回 Malformed: {err}"
    );
}
