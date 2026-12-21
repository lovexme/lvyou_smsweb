//! fix2/d 回归测试：正则展开总预算（空匹配 + 超长替换不打满 CPU）与正常替换回归。

use std::time::{Duration, Instant};

use lvyou_smsweb_rust::regex_shim::{
    compile, replace_all, replace_all_with_timeout, EngineKind, RegexShimError,
};

#[test]
fn linear_empty_match_huge_literal_replacement_errors_quickly() {
    let compiled = compile("(?:)", "").expect("compile should succeed");
    assert_eq!(compiled.engine_kind(), EngineKind::Linear);
    let text = "a".repeat(4096);
    let replacement = "x".repeat(500_000);

    let started = Instant::now();
    let err = replace_all(&compiled, &text, &replacement).unwrap_err();
    let elapsed = started.elapsed();

    assert!(
        matches!(err, RegexShimError::OutputTooLong { .. }),
        "expected OutputTooLong, got {err:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "expected fast failure within budget, took {elapsed:?}"
    );
}

#[test]
fn linear_empty_match_zero_expansion_template_budget_errors_quickly() {
    // 250000 个 \0 共 500000 字符；空匹配每次展开为 0 字节，输出长度不增长，
    // 依赖 MAX_EXPAND_BYTES_TOTAL 展开操作总预算在毫秒级中止而不打满 CPU。
    let compiled = compile("(?:)", "").expect("compile should succeed");
    assert_eq!(compiled.engine_kind(), EngineKind::Linear);
    let text = "a".repeat(4096);
    let replacement = r"\0".repeat(250_000);

    let started = Instant::now();
    let err = replace_all(&compiled, &text, &replacement).unwrap_err();
    let elapsed = started.elapsed();

    assert!(
        matches!(err, RegexShimError::OutputTooLong { .. }),
        "expected OutputTooLong from expand budget, got {err:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "expected fast failure within expand budget, took {elapsed:?}"
    );
}

#[test]
fn backtracking_empty_match_zero_expansion_template_budget_errors_quickly() {
    // 回溯引擎同样受 MAX_EXPAND_BYTES_TOTAL 约束。
    let compiled = compile("(?=.)", "").expect("compile should succeed");
    assert_eq!(compiled.engine_kind(), EngineKind::Backtracking);
    let text = "a".repeat(4096);
    let replacement = r"\0".repeat(250_000);

    let started = Instant::now();
    let err = replace_all_with_timeout(&compiled, &text, &replacement, Duration::from_secs(2))
        .unwrap_err();
    let elapsed = started.elapsed();

    assert!(
        matches!(err, RegexShimError::OutputTooLong { .. }),
        "expected OutputTooLong on backtracking expand budget, got {err:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "expected fast failure on backtracking expand budget, took {elapsed:?}"
    );
}

#[test]
fn normal_replace_linear_and_backtracking_regression() {
    let linear = compile(r"(\w+)=(\d+)", "").expect("compile linear");
    assert_eq!(linear.engine_kind(), EngineKind::Linear);
    assert_eq!(
        replace_all(&linear, "a=1 b=22 c=333", r"\1:\2").unwrap(),
        "a:1 b:22 c:333"
    );

    // 正常小规模空匹配替换仍成功
    let empty = compile("(?:)", "").expect("compile empty");
    assert_eq!(replace_all(&empty, "abc", "-").unwrap(), "-a-b-c-");

    // 正常回溯引擎替换仍成功
    let fancy = compile(r#"(?<="wps":")[^"]*(?=")"#, "").expect("compile fancy");
    assert_eq!(fancy.engine_kind(), EngineKind::Backtracking);
    assert_eq!(
        replace_all(&fancy, r#"{"wps":"old","uip":"1.2.3.4"}"#, "new").unwrap(),
        r#"{"wps":"new","uip":"1.2.3.4"}"#
    );
}

#[test]
fn empty_match_optimization_keeps_literals_and_lookahead_captures() {
    let empty = compile("(?:)", "").unwrap();
    assert_eq!(replace_all(&empty, "ab", r"<\0>").unwrap(), "<>a<>b<>");
    let ahead = compile("(?=(.))", "").unwrap();
    assert_eq!(replace_all(&ahead, "ab", r"\1").unwrap(), "aabb");
    let mixed = compile("a*", "").unwrap();
    assert_eq!(replace_all(&mixed, "baac", r"\0").unwrap(), "baac");
}
