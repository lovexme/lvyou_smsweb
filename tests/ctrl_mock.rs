//! 阶段1 A路：ctrl 客户端 + mock 设备集成测试（全部 mock 假设，未真机验证）。
use lvyou_smsweb_rust::ctrl::{redact, CtrlClient, CtrlError, DeviceTarget};
use lvyou_smsweb_rust::mock_device::{spawn_mock, MockConfig};
use std::time::Duration;

fn target(addr: std::net::SocketAddr, token: Option<&str>) -> DeviceTarget {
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

#[tokio::test]
async fn fetch_token_and_telhangup_success() {
    let (addr, handle) = spawn_mock(MockConfig::default()).await;
    let c = client();
    let t = target(addr, None);
    let tok = c.fetch_token(&t).await.expect("fetch_token 应成功");
    assert_eq!(tok, "mock-token");
    let out = c
        .call(&t, "telhangup", &["1"])
        .await
        .expect("telhangup 应成功");
    assert_eq!(out.code, 0);
    assert_eq!(out.value, serde_json::json!(""));
    // 请求记录：cmd/p 保留，token 打码
    let reqs = handle.requests_snapshot();
    let ctrl_req = reqs
        .iter()
        .find(|r| r.path == "/ctrl")
        .expect("应记录 /ctrl");
    assert!(
        ctrl_req.query.contains("cmd=telhangup"),
        "query={}",
        ctrl_req.query
    );
    assert!(ctrl_req.query.contains("p1=1"));
    assert!(
        ctrl_req.query.contains("token=***"),
        "token 必须打码: {}",
        ctrl_req.query
    );
    assert!(!ctrl_req.query.contains("mock-token"));
}

#[tokio::test]
async fn fetch_token_html_wrap_stripped() {
    let cfg = MockConfig {
        token_html_wrap: true,
        ..MockConfig::default()
    };
    let (addr, _h) = spawn_mock(cfg).await;
    let tok = client().fetch_token(&target(addr, None)).await.unwrap();
    assert_eq!(tok, "mock-token");
}

#[tokio::test]
async fn business_failure_not_fake_success() {
    let (addr, handle) = spawn_mock(MockConfig::default()).await;
    *handle.fail_next_cmd.lock().unwrap() = Some("telhangup".into());
    let err = client()
        .call(&target(addr, Some("mock-token")), "telhangup", &["1"])
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CtrlError::BusinessFailed {
                code: Some(200),
                ..
            }
        ),
        "err={err:?}"
    );
    // 参数错误 101 同样不假成功
    let err = client()
        .call(&target(addr, Some("mock-token")), "telhangup", &["9"])
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CtrlError::BusinessFailed {
                code: Some(101),
                ..
            }
        ),
        "err={err:?}"
    );
}

#[tokio::test]
async fn token_rotation_retry_once_success() {
    let (addr, handle) = spawn_mock(MockConfig::default()).await;
    // 设备侧 token 已轮换，客户端手里是旧 token
    handle.rotate_token("rotated-token");
    let out = client()
        .call(&target(addr, Some("stale-token")), "ping", &[])
        .await
        .expect("清缓存重抓后应成功");
    assert_eq!(out.code, 0);
    // 两次 /ctrl（旧 token 失败 + 新 token 成功）+ passwdMgr 重抓
    let reqs = handle.requests_snapshot();
    assert_eq!(reqs.iter().filter(|r| r.path == "/ctrl").count(), 2);
    assert!(reqs.iter().any(|r| r.path == "/mgr"));
}

#[tokio::test]
async fn dangerous_unconfirmed_sends_nothing() {
    let (addr, handle) = spawn_mock(MockConfig::default()).await;
    let err = client()
        .call_dangerous(&target(addr, Some("mock-token")), "restart", &["5"], false)
        .await
        .unwrap_err();
    assert!(matches!(err, CtrlError::ConfirmRequired));
    assert!(
        handle.requests_snapshot().is_empty(),
        "未确认不得发任何请求"
    );
    // 确认后可执行且状态可断言
    let out = client()
        .call_dangerous(&target(addr, Some("mock-token")), "restart", &["5"], true)
        .await
        .unwrap();
    assert_eq!(out.value, serde_json::json!("5"));
    assert!(handle
        .executed
        .lock()
        .unwrap()
        .contains(&"restart".to_string()));
}

#[tokio::test]
async fn public_and_domain_blocked() {
    let c = client();
    for base in [
        "http://8.8.8.8",
        "http://example.com",
        "http://[2606:4700:4700::1111]",
    ] {
        let t = DeviceTarget {
            base_url: base.into(),
            user: "admin".into(),
            password: "x".into(),
            token: Some("t".into()),
        };
        let err = c.call(&t, "ping", &[]).await.unwrap_err();
        assert!(matches!(err, CtrlError::Blocked(_)), "{base} err={err:?}");
    }
}

#[tokio::test]
async fn loopback_gate() {
    let (addr, _h) = spawn_mock(MockConfig::default()).await;
    let denied = CtrlClient::new(Duration::from_secs(3), false);
    let err = denied
        .call(&target(addr, Some("mock-token")), "ping", &[])
        .await
        .unwrap_err();
    assert!(matches!(err, CtrlError::Blocked(_)), "err={err:?}");
    let allowed = client();
    assert_eq!(
        allowed
            .call(&target(addr, Some("mock-token")), "ping", &[])
            .await
            .unwrap()
            .code,
        0
    );
}

#[tokio::test]
async fn top5_shapes() {
    let (addr, handle) = spawn_mock(MockConfig::default()).await;
    let c = client();
    let t = target(addr, Some("mock-token"));

    // askwfstore：val 是 JSON 数组字符串，pwd 脱敏
    let out = c.call(&t, "askwfstore", &[]).await.unwrap();
    let arr: serde_json::Value = serde_json::from_str(out.value.as_str().unwrap()).unwrap();
    assert_eq!(arr[0]["ssid"], "mockwifi");
    assert_eq!(arr[0]["pwd"], "mo*******23");
    // delwf 改变状态后 askwfstore 为空
    let out = c
        .call_dangerous(&t, "delwf", &["MockWiFi"], true)
        .await
        .unwrap();
    assert_eq!(out.value, serde_json::json!("MockWiFi"));
    let out = c.call(&t, "askwfstore", &[]).await.unwrap();
    assert_eq!(out.value, serde_json::json!("[]"));
    assert!(handle.wifi_store.lock().unwrap().is_empty());

    // stat/readcard：无 val，value = raw 本体
    let out = c.call(&t, "stat", &[]).await.unwrap();
    assert_eq!(out.value["subType"], 46);
    assert_eq!(out.value["slotInfo"]["slot1_sta"], "OK");
    let out = c.call(&t, "readcard", &["2"]).await.unwrap();
    assert_eq!(out.value["slot"], 2);
    assert!(out.value["iccId"].as_str().unwrap().starts_with("8986"));

    // slotrst / ping
    assert_eq!(
        c.call_dangerous(&t, "slotrst", &["1", "10"], true)
            .await
            .unwrap()
            .code,
        0
    );
    assert_eq!(
        c.call(&t, "ping", &[]).await.unwrap().value,
        serde_json::json!("")
    );

    // HTTP 日志只读三件套
    assert_eq!(
        c.call(&t, "askreqlog", &[]).await.unwrap().value,
        serde_json::json!("1,1")
    );
    let out = c.call(&t, "askhttplogcnt", &[]).await.unwrap();
    let cnt: serde_json::Value = serde_json::from_str(out.value.as_str().unwrap()).unwrap();
    assert_eq!(cnt, serde_json::json!({"ok": 1, "err": 1}));
    let out = c.call(&t, "askhttplog", &["ok", "0"]).await.unwrap();
    assert!(out.value.as_str().unwrap().contains("|200|"));
    // v5.1.1（08）：越界 type=402/subType=74/code=200 是无记录终止语义
    let out = c.call(&t, "askhttplog", &["ok", "5"]).await.unwrap();
    assert!(out.no_record, "out={out:?}");
    assert_eq!(out.code, 200);
}

#[tokio::test]
async fn timeout_classified() {
    let cfg = MockConfig {
        delay_ms: 600,
        ..MockConfig::default()
    };
    let (addr, _h) = spawn_mock(cfg).await;
    let c = CtrlClient::new(Duration::from_millis(80), true);
    let err = c
        .call(&target(addr, Some("mock-token")), "ping", &[])
        .await
        .unwrap_err();
    assert!(matches!(err, CtrlError::Timeout), "err={err:?}");
}

#[tokio::test]
async fn wrong_password_auth_failed() {
    let (addr, _h) = spawn_mock(MockConfig::default()).await;
    let mut t = target(addr, None);
    t.password = "wrong".into();
    let err = client().fetch_token(&t).await.unwrap_err();
    assert!(matches!(err, CtrlError::AuthFailed(_)), "err={err:?}");
    assert!(!format!("{err}").contains("wrong"));
}

#[tokio::test]
async fn digest_variants() {
    // SHA-256 + opaque；MD5-sess 无 qop
    for cfg in [
        MockConfig {
            algorithm: "SHA-256".into(),
            opaque: Some("opaque123".into()),
            ..MockConfig::default()
        },
        MockConfig {
            algorithm: "MD5-sess".into(),
            qop: None,
            ..MockConfig::default()
        },
        MockConfig {
            qop: Some("auth,auth-int".into()),
            ..MockConfig::default()
        },
    ] {
        let (addr, _h) = spawn_mock(cfg).await;
        let tok = client()
            .fetch_token(&target(addr, None))
            .await
            .expect("Digest 变体应成功");
        assert_eq!(tok, "mock-token");
    }
}

#[tokio::test]
async fn call_many_ordered() {
    let (addr, _h) = spawn_mock(MockConfig::default()).await;
    let t = target(addr, Some("mock-token"));
    let items = vec![
        (t.clone(), "ping".to_string(), vec![]),
        (t.clone(), "telhangup".to_string(), vec!["3".to_string()]),
        (t.clone(), "askreqlog".to_string(), vec![]),
    ];
    let results = client().call_many(items, 2, Duration::from_millis(1)).await;
    assert_eq!(results.len(), 3);
    assert!(results[0].is_ok());
    assert!(matches!(
        results[1],
        Err(CtrlError::BusinessFailed {
            code: Some(101),
            ..
        })
    ));
    assert_eq!(results[2].as_ref().unwrap().value, serde_json::json!("1,1"));
}

#[test]
fn redact_masks_secrets() {
    assert_eq!(redact("token=abc123&cmd=ping"), "token=***&cmd=ping");
    assert_eq!(
        redact(r#"{"TOKEN":"xyz","password": "p1"}"#),
        r#"{"TOKEN":"***","password": "***"}"#
    );
    assert!(!redact("Authorization: Digest response=\"deadbeef\"").contains("deadbeef"));
}

#[test]
fn redact_quoted_and_compound_secrets() {
    let fixture = r#"{"wifi_password":"one two&three\"four'five","custom_token":"abc def","note":"safe"}"#;
    let result = redact(fixture);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&result).unwrap()["wifi_password"], "***");
    assert!(!result.contains("three"));
    assert!(!result.contains("def"));
    assert_eq!(redact("Authorization: Bearer fixture-token"), "Authorization: Bearer ***");
    assert!(!redact("Authorization: Digest response=\"private\"").contains("private"));
}
