//! 阶段1 C路：用户正则兼容垫片测试。
//! 语义对拍基准为 Python `re` 实测（本机无 PyPI `regex` 模块，差异处已在
//! `src/regex_shim.rs` 模块头标注）；Rust 两引擎行为以本文件真跑结果为准。

use std::time::{Duration, Instant};

use lvyou_smsweb_rust::regex_shim::{
    compile, replace_all, replace_all_with_timeout, EngineKind, RegexShimError, MAX_PATTERN_CHARS,
    MAX_REPLACEMENT_CHARS, MAX_TEXT_BYTES,
};

fn run(pattern: &str, flags: &str, text: &str, replacement: &str) -> String {
    let compiled = compile(pattern, flags).expect("compile should succeed");
    replace_all(&compiled, text, replacement).expect("replace should succeed")
}

#[test]
fn ordinary_replace_uses_linear_engine() {
    let compiled = compile(r"(\d+)-(\d+)", "").unwrap();
    assert_eq!(compiled.engine_kind(), EngineKind::Linear);
    assert_eq!(compiled.capture_group_count(), 2);
    assert_eq!(
        replace_all(&compiled, "date 2026-12 end", r"\2/\1").unwrap(),
        "date 12/2026 end"
    );
}

#[test]
fn lookaround_config_scenario_uses_backtracking_engine() {
    // 原版风格：只改 wps 的值，靠环视锚定键名与后续键，不动 uip。
    let compiled = compile(r#"(?<="wps":")[^"]*(?=","uip")"#, "").unwrap();
    assert_eq!(compiled.engine_kind(), EngineKind::Backtracking);
    let config = r#"{"wps":"old-pass","uip":"192.168.1.10","forwardUrl":"http://old"}"#;
    assert_eq!(
        replace_all(&compiled, config, "new-pass").unwrap(),
        r#"{"wps":"new-pass","uip":"192.168.1.10","forwardUrl":"http://old"}"#
    );
}

#[test]
fn lookahead_only_replaces_value_before_marker() {
    // 前端示例风格 (?=...)：只替换后面跟着 ,"uip" 的那段。
    let compiled = compile(r#"[^"]+(?=","uip")"#, "").unwrap();
    assert_eq!(compiled.engine_kind(), EngineKind::Backtracking);
    assert_eq!(
        replace_all(&compiled, r#"{"wps":"abc","uip":"x"}"#, "XYZ").unwrap(),
        r#"{"wps":"XYZ","uip":"x"}"#
    );
}

#[test]
fn backreference_in_pattern() {
    let compiled = compile(r"(\w+) \1", "").unwrap();
    assert_eq!(compiled.engine_kind(), EngineKind::Backtracking);
    assert_eq!(
        replace_all(&compiled, "foo foo bar bar baz", r"[\1]").unwrap(),
        "[foo] [bar] baz"
    );
}

#[test]
fn named_group_both_syntaxes_and_named_backref() {
    // (?P<name>) 与 (?<name>) 都应可用，\g<name> 替换。
    assert_eq!(
        run(
            r"(?P<word>\w+)@(?P<host>\w+)",
            "",
            "user@example",
            r"\g<host>:\g<word>"
        ),
        "example:user"
    );
    assert_eq!(
        run(
            r"(?<word>\w+)@(?<host>\w+)",
            "",
            "user@example",
            r"\g<host>:\g<word>"
        ),
        "example:user"
    );
    // (?P=name) 命名反引走 fancy。
    let compiled = compile(r"(?P<w>\w+) (?P=w)", "").unwrap();
    assert_eq!(compiled.engine_kind(), EngineKind::Backtracking);
    assert_eq!(replace_all(&compiled, "ha ha ho", "X").unwrap(), "X ho");
}

#[test]
fn flags_i_m_s() {
    assert_eq!(run("abc", "i", "aBc AbC", "x"), "x x");
    assert_eq!(run("^b", "m", "a\nb\nb", "x"), "a\nx\nx");
    assert_eq!(run("a.b", "s", "a\nb", "x"), "x");
    assert_eq!(run("a.b", "", "a\nb", "x"), "a\nb");
    // 重复 flags 容忍（对齐原版逐字解析）。
    assert_eq!(run("abc", "ii", "ABC", "x"), "x");
}

#[test]
fn flags_apply_on_backtracking_engine_too() {
    // (?ims) 前缀注入 fancy 后与环视共存。
    assert_eq!(run("A(?=B)", "i", "ab", "x"), "xb");
    assert_eq!(run("^b(?=c)", "m", "a\nbc", "x"), "a\nxc");
    assert_eq!(run("a.b(?=c)", "s", "a\nbc", "x"), "xc");
}

#[test]
fn invalid_flag_rejected() {
    for flags in ["x", "g", "imx", "I"] {
        let err = compile("abc", flags).unwrap_err();
        assert!(
            matches!(err, RegexShimError::InvalidFlags { .. }),
            "flags={flags} err={err}"
        );
    }
}

#[test]
fn length_limits() {
    let long_pattern = "a".repeat(MAX_PATTERN_CHARS + 1);
    assert!(matches!(
        compile(&long_pattern, "").unwrap_err(),
        RegexShimError::PatternTooLong { .. }
    ));
    // 恰好上限可编译。
    assert!(compile(&"a".repeat(MAX_PATTERN_CHARS), "").is_ok());

    let compiled = compile("a", "").unwrap();
    let long_replacement = "x".repeat(MAX_REPLACEMENT_CHARS + 1);
    assert!(matches!(
        replace_all(&compiled, "a", &long_replacement).unwrap_err(),
        RegexShimError::ReplacementTooLong { .. }
    ));
    let long_text = "a".repeat(MAX_TEXT_BYTES + 1);
    assert!(matches!(
        replace_all(&compiled, &long_text, "x").unwrap_err(),
        RegexShimError::TextTooLong { .. }
    ));
}

#[test]
fn invalid_pattern_rejected() {
    for pattern in ["(a", "[a-", "a{2,1}", "*a"] {
        let err = compile(pattern, "").unwrap_err();
        assert!(
            matches!(err, RegexShimError::InvalidPattern { .. }),
            "pattern={pattern} err={err}"
        );
    }
}

#[test]
fn catastrophic_backtracking_times_out_without_hanging() {
    // (?!) 强制走 fancy 且永不成功，(a+)+ 枚举全部分区 → 指数回溯。
    let compiled = compile(r"^(a+)+$(?!)", "").unwrap();
    assert_eq!(compiled.engine_kind(), EngineKind::Backtracking);
    let text = "a".repeat(40);
    let started = Instant::now();
    let err =
        replace_all_with_timeout(&compiled, &text, "x", Duration::from_millis(50)).unwrap_err();
    assert!(matches!(err, RegexShimError::Timeout { .. }), "err={err}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "timeout path took {:?}",
        started.elapsed()
    );
}

#[test]
fn dollar_is_literal_in_replacement() {
    // Python 中 $1 是字面文本，不是组引用。
    assert_eq!(run(r"(\d+)", "", "price 5", "$1"), "price $1");
    assert_eq!(run(r"(\d+)", "", "5", "$$"), "$$");
    assert_eq!(run("x", "", "x", r"cost \$5"), "cost $5");
}

#[test]
fn backslash_literal_and_control_escapes_in_replacement() {
    assert_eq!(run("x", "", "x", r"a\\b"), r"a\b");
    assert_eq!(run("x", "", "x", r"a\nb\tc"), "a\nb\tc");
}

#[test]
fn whole_match_references() {
    assert_eq!(run(r"\d+", "", "a123b", r"[\g<0>]"), "a[123]b");
    // \0 按设计文档映射为整个匹配（有意偏离 Python 的 NUL 语义）。
    assert_eq!(run(r"\d+", "", "a123b", r"[\0]"), "a[123]b");
}

#[test]
fn group_number_ambiguity_matches_python() {
    // \g<1>0 无歧义：组1 + 字面 0。
    assert_eq!(run("(a)", "", "a", r"\g<1>0"), "a0");
    // \10 是组10：只有 1 组时报错（Python 实测 invalid group reference 10）。
    let compiled = compile("(a)", "").unwrap();
    assert!(matches!(
        replace_all(&compiled, "a", r"\10").unwrap_err(),
        RegexShimError::ReplacementInvalid { .. }
    ));
    // \12 是组12：只有 2 组时报错，而非组1+字面2。
    let compiled = compile("(a)(b)", "").unwrap();
    assert!(matches!(
        replace_all(&compiled, "ab", r"\12").unwrap_err(),
        RegexShimError::ReplacementInvalid { .. }
    ));
    // 真有 10 组时 \10 取组10。
    assert_eq!(
        run("(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)", "", "abcdefghij", r"\10"),
        "j"
    );
}

#[test]
fn replacement_invalid_cases() {
    let compiled = compile("(?P<n>a)", "").unwrap();
    for replacement in [
        r"\g<nope>",
        r"\g<2>",
        r"\9",
        r"\d",
        "trail\\",
        r"\g",
        r"\g<>",
        r"\g<-1>",
    ] {
        let err = replace_all(&compiled, "a", replacement).unwrap_err();
        assert!(
            matches!(err, RegexShimError::ReplacementInvalid { .. }),
            "replacement={replacement} err={err}"
        );
    }
}

#[test]
fn unmatched_group_expands_to_empty() {
    assert_eq!(run("(a)|(b)", "", "b", r"[\1][\2]"), "[][b]");
}

#[test]
fn unsupported_constructs_rejected_explicitly() {
    for pattern in [
        r"\h+",          // Python 水平空白 vs fancy 十六进制，语义冲突
        r"\v",           // Python 垂直空白类
        r"a{e<=1}",      // 模糊匹配
        r"(?e)a",        // 模糊标志
        r"\Qa.b\E",      // 字面引用
        r"a(?#comment)", // 注释组
        r"(?R)",         // 递归
        r"(a)(?1)",      // 子程序调用
    ] {
        let err = compile(pattern, "").unwrap_err();
        assert!(
            matches!(err, RegexShimError::Unsupported { .. }),
            "pattern={pattern} err={err}"
        );
    }
    // 字符类/转义内的字面量不误伤。
    assert_eq!(run(r"[(?=]", "", "(?=", "x"), "xxx");
    assert_eq!(run(r"\\h", "", r"\h", "x"), "x");
}

#[test]
fn backslash_z_converted_to_absolute_end() {
    // Python \Z = 字符串绝对结尾；不转换时 fancy \Z 会在末尾换行前命中。
    assert_eq!(run(r"a\Z", "", "a", "x"), "x");
    assert_eq!(run(r"a\Z", "", "a\n", "x"), "a\n");
}

#[test]
fn atomic_group_and_conditional_via_fancy() {
    let compiled = compile(r"^a(?>bc|b)c$", "").unwrap();
    assert_eq!(compiled.engine_kind(), EngineKind::Backtracking);
    assert_eq!(replace_all(&compiled, "abcc", "x").unwrap(), "x");
    assert_eq!(replace_all(&compiled, "abc", "x").unwrap(), "abc");
    // 条件组 (?(1)...) fancy 支持。
    assert_eq!(run(r"(a)?b(?(1)c|d)", "", "abc bd", "x"), "x x");
}

#[test]
fn possessive_quantifier_support() {
    // 占有量词 a*+：fancy-regex 支持度实测锁定（Python regex 支持）。
    // regex crate 会把 a*+ 当嵌套量词静默改义，垫片检出后强制走 fancy。
    let compiled = compile(r"a*+b", "").unwrap();
    assert_eq!(compiled.engine_kind(), EngineKind::Backtracking);
    assert_eq!(replace_all(&compiled, "aab", "x").unwrap(), "x");
    // 占有后不回吐：^a*+a$ 对 aaa 不匹配（普通 a*a 会匹配）。
    let compiled = compile(r"^a*+a$", "").unwrap();
    assert_eq!(compiled.engine_kind(), EngineKind::Backtracking);
    assert_eq!(replace_all(&compiled, "aaa", "x").unwrap(), "aaa");
    // {n,m}+ 与字符类后占有量词同样检出；lazy 量词仍走线性引擎。
    assert_eq!(
        compile(r"a{2,3}+", "").unwrap().engine_kind(),
        EngineKind::Backtracking
    );
    assert_eq!(
        compile(r"[a]++", "").unwrap().engine_kind(),
        EngineKind::Backtracking
    );
    assert_eq!(
        compile(r"a*?b", "").unwrap().engine_kind(),
        EngineKind::Linear
    );
    assert_eq!(
        compile(r"a+?", "").unwrap().engine_kind(),
        EngineKind::Linear
    );
}

#[test]
fn known_differences_locked() {
    // $ 无 m 时 Rust 不匹配末尾换行之前（Python 会命中），现状锁死，见模块头。
    assert_eq!(run("a$", "", "a\n", "x"), "a\n");
    // 空匹配相邻语义：Python 得 -a--b--c-，Rust 两引擎得 -a-b-c-。
    assert_eq!(run("x*", "", "axbxc", "-"), "-a-b-c-");
    // Unicode \d 两边对齐（阿拉伯-印度数字）。
    assert_eq!(run(r"\d+", "", "a٣٤5b", "x"), "axb");
}

#[test]
fn empty_pattern_and_no_match() {
    assert_eq!(run("", "", "ab", "-"), "-a-b-");
    assert_eq!(run("zzz", "", "abc", "x"), "abc");
    // fancy 路径无匹配原样返回。
    assert_eq!(run("z(?=z)", "", "abc", "x"), "abc");
}
