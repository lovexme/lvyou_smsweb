//! 阶段1 C路：用户正则兼容垫片（原型，尚未接批量配置路由）。
//!
//! 背景：原版批量配置用 PyPI `regex` 库执行用户 pattern/replacement
//! （`backend/routes/config.py:83-102`），支持环视/反向引用，前端示例含 `(?=...)`。
//! Rust `regex` crate 是线性自动机，不支持环视/反引；`fancy-regex` 在其上补了
//! 回溯引擎（环视、反引、原子组、条件组等），但无线性时间保证。
//! 策略见 `docs/device-protocol.md` §7.2 与 `docs/contract.md` §1.6：
//!
//! - 编译：先 `regex` crate（线性、免疫 ReDoS），失败再 `fancy-regex`；
//!   两边都失败 → [`RegexShimError::InvalidPattern`]。引擎种类可经
//!   [`CompiledUserRegex::engine_kind`] 查询。
//! - flags 只认 `i`/`m`/`s`（对齐原版，其它字符报错）；pattern ≤10000 字符、
//!   replacement ≤524288 字符（对齐原版 `BMCONFIGMAXCHARS`）；文本 ≤2MiB
//!   （原版无此上限，垫片新增防内存放大，配置全文量级远小于此）。
//! - 替换语法 Python → Rust 转换（见 [`convert_replacement`]）：两引擎替换语法
//!   均为 `$1`/`${name}`/`$$`（fancy-regex 0.14 源码 `expand.rs` 与 regex crate
//!   同源，已核对），故统一转换后分别喂给两引擎。
//! - 超时隔离：fancy 路径在独立线程执行 + `recv_timeout`，默认 1s
//!   （对齐原版 `BMUSERREGEXTIMEOUT`）；超时/回溯超限返回
//!   [`RegexShimError::Timeout`]，不产出部分结果。线性路径无 ReDoS，不开线程，
//!   timeout 参数对其不生效（API 保持一致）。
//!
//! # 与 Python `regex` 的已知差异
//!
//! 已做转换对齐的：
//! - 命名组 `(?P<name>...)` 与 `(?<name>...)` 两引擎原生都支持，无需转换
//!   （fancy-regex 语法表明确含 `(?P<name>)`、`(?P=name)`，已实测）。
//! - `\Z`（Python：字符串绝对结尾）→ `\z`。不转换的话 fancy-regex 的 `\Z`
//!   是「结尾或末尾换行之前」，语义不同；字符类内的 `\Z` 不转换（Python 中
//!   为字面 `Z` 的边角情形，两引擎多半编译报错，见待确认项）。
//! - 替换串 `\1`–`\9`、`\g<name>`、`\g<0>`、`\\`、`\n`/`\r`/`\t`/`\a`/`\f`/`\v`
//!   按 Python 模板语义转换；字面 `$` 转义为 `$$`。
//!
//! 明确报错（[`RegexShimError::Unsupported`]，绝不静默改义）：
//! - `\h`/`\H`/`\v`/`\V`：Python `regex` 中是水平/垂直空白类，fancy-regex 中
//!   `\h`/`\H` 是十六进制数字、Rust `\v` 只是垂直制表符，语义冲突故拒绝。
//! - 模糊匹配 `a{e<=1}` 等 `{e/i/d/s<=...}` 量词、`(?e)`/`(?f)` 标志组：
//!   Python `regex` 独有，两引擎均不支持（`{e<=1}` 在 Rust 中会被当字面量，
//!   不拦截即静默改义）。
//! - `\Q...\E` 字面引用、`(?#注释)`、递归/子程序调用 `(?R)`/`(?&name)`/
//!   `(?P>name)`/`(?1)`：两引擎不支持。
//!
//! 语义可能不同、暂不拦截（待用户真实样本确认，见下）：
//! - Unicode 类：`\d`/`\w`/`\s` 两边默认均为 Unicode 语义，大体对齐；
//!   细节有别，如 Python `\s` 含 `\x1c`–`\x1f`，Rust `\s`（Unicode
//!   `White_Space`）不含；`\w` 的连接符/标记字符集合亦有细微差异。
//! - `.`：两边默认不匹配 `\n`，`s` 标志后匹配任意字符，对齐。
//! - `$`（无 `m`）：Python 匹配字符串结尾或末尾换行之前，Rust 只匹配
//!   结尾（`a$` 对 `"a\n"` 在 Python 命中、Rust 不命中，已用测试锁死现状）。
//!   配置文本通常无末尾换行，影响面小；如样本证明需要，再做转换。
//! - 空匹配相邻语义：Python `sub('x*','-','axbxc')` 得 `-a--b--c-`
//!   （非空匹配后紧邻的空匹配也替换），Rust 两引擎得 `-a-b-c-`。
//! - 替换串 `\0`：按设计文档 §7.2 映射为整个匹配 `$0`；Python 中 `\0`
//!   实为 NUL 字符（八进制），属有意偏离——用户写 `\0` 几乎必然是想要
//!   整个匹配。`\01` 因此是「整个匹配 + 字面 1」，非 `\x01`。
//! - 替换串 `\` + 标点（如 `\$`）：Python `re` 报错、`regex` 库较宽容；
//!   垫片按字面字符处理。`\` + 字母（未知转义）报错，对齐 Python。
//! - `\K`（keep-out）、`\G`（上次匹配结束锚点）：fancy-regex 支持且语义
//!   与 Python `regex` 名义相同，但在 `replace_all` 迭代语境下的细节
//!   未逐一对拍，待样本确认。
//! - 原子组 `(?>...)`、条件组 `(?(1)a|b)`、占有量词 `a*+`：fancy-regex
//!   均支持（已实测）。注意 `regex` crate 会把 `a*+` 当嵌套量词 `(a*)+`
//!   静默接受、丢失占有语义，故垫片预处理检出占有量词时强制走回溯引擎。
//!   Python 独有的 `(?a)`/`(?L)`/
//!   `(?u)` 等内联标志、`\p{...}` 属性名差异、八进制转义等，编译失败时
//!   归入 `InvalidPattern`，错误详情含两引擎原文。
//! - 大小写不敏感的 Unicode 折叠细节（如 `ß`/`SS`、土耳其语 i）两边
//!   实现不同，边角情形可能不一致。
//!
//! # 待用户真实样本确认项（V17）
//!
//! 1. 存量 pattern 是否真的在用环视/反引/原子组/条件组，各占多少——
//!    决定 fancy 路径是常态还是兜底。
//! 2. 是否有人用 `\h`/`\v`、模糊匹配、`\Q`、递归——现为明确报错，
//!    样本若证明在用，需做语义转换而非拒绝。
//! 3. replacement 实际写法：`\g<name>`、`\10` 歧义、字面 `$`、`\0`
//!    是否出现，验证转换规则与真实习惯一致。
//! 4. pattern 是否依赖 `$` 匹配末尾换行之前、空匹配相邻替换、
//!    `\s` 含 `\x1c`–`\x1f` 等边角语义。
//! 5. 配置文本实际大小与 pattern 复杂度——校准 2MiB 文本上限、
//!    1s 超时与回溯上限是否误伤合法用例。

use std::fmt;
use std::sync::{mpsc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// pattern 长度上限（字符数，对齐原版 10000）。
pub const MAX_PATTERN_CHARS: usize = 10_000;
/// replacement 长度上限（字符数，对齐原版 `BMCONFIGMAXCHARS` 默认 524288）。
pub const MAX_REPLACEMENT_CHARS: usize = 524_288;
/// 待替换文本大小上限（字节）。原版无此限，垫片新增；配置全文远小于 2MiB。
pub const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
/// 替换结果大小上限（字节）。防短/大文本配超长 replacement 内存放大 OOM。
pub const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
/// 默认执行超时（对齐原版 `BMUSERREGEXTIMEOUT` 默认 1.0s）。
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(1);

/// fancy-regex 回溯步数上限（其默认值）。与线程超时双保险：
/// 回溯超限先于或后于超时触发时都归为 [`RegexShimError::Timeout`]。
const BACKTRACK_LIMIT: usize = 1_000_000;
/// 编译产物大小上限（字节，近似）。防 10000 字符 pattern 编译出巨型自动机；
/// fancy 的 delegate 上限按子正则个数倍增，实际总量可能数倍于此。
const COMPILED_SIZE_LIMIT: usize = 4 * 1024 * 1024;
/// 单次替换中累计展开操作总预算（字节）。防空匹配（如 `(?:)`）配超长
/// 零展开替换模板（如大量 `\0`）时输出长度不增长、绕过 [`MAX_OUTPUT_BYTES`]
/// 而在循环内反复扫描替换模板打满 CPU。
const MAX_EXPAND_BYTES_TOTAL: usize = 64 * 1024 * 1024;
/// 回溯引擎独立执行线程的最大并发数。超时后旧线程可能尚未立即退出，
/// 限制并发数防止线程堆积耗尽 CPU 与系统线程资源。
const MAX_CONCURRENT_FANCY_THREADS: usize = 4;

static ACTIVE_FANCY_THREADS: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// 回溯引擎线程并发计数守卫：在执行线程内部持有，确保线程真正退出（含 panic
/// 或 spawn 失败）后才归还名额，避免超时未退出的线程绕过并发上限。
/// 满额时在调用方超时预算内有界等待空位，避免正常并发（如批量预览/写入）被零等待误杀。
struct FancyThreadGuard;

impl FancyThreadGuard {
    fn try_acquire(timeout: Duration) -> Option<Self> {
        let (lock, cvar) = &ACTIVE_FANCY_THREADS;
        let deadline = Instant::now() + timeout;
        let mut active = lock.lock().unwrap_or_else(|e| {
            lock.clear_poison();
            e.into_inner()
        });
        while *active >= MAX_CONCURRENT_FANCY_THREADS {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return None;
            };
            if remaining.is_zero() {
                return None;
            }
            let (next_active, wait_res) =
                cvar.wait_timeout(active, remaining).unwrap_or_else(|e| {
                    lock.clear_poison();
                    e.into_inner()
                });
            active = next_active;
            if *active < MAX_CONCURRENT_FANCY_THREADS {
                break;
            }
            if wait_res.timed_out() {
                return None;
            }
        }
        *active += 1;
        Some(Self)
    }
}

impl Drop for FancyThreadGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &ACTIVE_FANCY_THREADS;
        {
            let mut active = lock.lock().unwrap_or_else(|e| {
                lock.clear_poison();
                e.into_inner()
            });
            *active = active.saturating_sub(1);
        }
        cvar.notify_one();
    }
}

/// 垫片错误。文案为中文人话，可直接作为单台 `error` 展示；
/// `detail` 中可能含引擎英文原文，供排查。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegexShimError {
    /// pattern 超过 [`MAX_PATTERN_CHARS`] 字符。
    PatternTooLong { limit: usize, actual: usize },
    /// replacement 超过 [`MAX_REPLACEMENT_CHARS`] 字符。
    ReplacementTooLong { limit: usize, actual: usize },
    /// 文本超过 [`MAX_TEXT_BYTES`] 字节。
    TextTooLong { limit: usize, actual: usize },
    /// 替换结果超过 [`MAX_OUTPUT_BYTES`] 字节（防内存放大/OOM）。
    OutputTooLong { limit: usize, actual: usize },
    /// flags 含 `i`/`m`/`s` 以外字符（对齐原版）。
    InvalidFlags { detail: String },
    /// 两引擎均编译失败。
    InvalidPattern { detail: String },
    /// replacement 模板不合法（组引用不存在、未知转义等，对齐 Python 报错语义）。
    ReplacementInvalid { detail: String },
    /// fancy 路径执行超时或回溯超限；不产出部分结果。
    Timeout { limit: Duration },
    /// Python `regex` 独有、两引擎均不支持或语义冲突的构造，明确拒绝。
    Unsupported { detail: String },
}

impl fmt::Display for RegexShimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegexShimError::PatternTooLong { limit, actual } => {
                write!(f, "正则表达式过长：{actual} 字符，上限 {limit} 字符")
            }
            RegexShimError::ReplacementTooLong { limit, actual } => {
                write!(f, "替换内容过长：{actual} 字符，上限 {limit} 字符")
            }
            RegexShimError::TextTooLong { limit, actual } => {
                write!(f, "配置文本过大：{actual} 字节，上限 {limit} 字节")
            }
            RegexShimError::OutputTooLong { limit, actual } => {
                write!(f, "替换结果过大：{actual} 字节，上限 {limit} 字节")
            }
            RegexShimError::InvalidFlags { detail } => write!(f, "正则标志位无效：{detail}"),
            RegexShimError::InvalidPattern { detail } => {
                write!(f, "正则表达式无效：{detail}")
            }
            RegexShimError::ReplacementInvalid { detail } => {
                write!(f, "替换内容无效：{detail}")
            }
            RegexShimError::Timeout { limit } => write!(
                f,
                "正则执行超时（上限 {:.3} 秒）或回溯超限，已放弃本次替换，请简化正则表达式",
                limit.as_secs_f64()
            ),
            RegexShimError::Unsupported { detail } => {
                write!(f, "该正则包含 Rust 版不支持的构造：{detail}，请改写")
            }
        }
    }
}

impl std::error::Error for RegexShimError {}

/// 实际走的引擎。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineKind {
    /// `regex` crate 线性引擎：无环视/反引等构造时走此路，免疫 ReDoS。
    Linear,
    /// `fancy-regex` 回溯引擎：环视/反引/原子组等构造落此路，有超时隔离。
    Backtracking,
}

enum Engine {
    Linear(regex::Regex),
    Backtracking(fancy_regex::Regex),
}

/// 编译好的用户正则。预览与写入应共用同一份编译结果与同一份原文快照
/// （`docs/device-protocol.md` §7.2），避免预览/写入不一致。
pub struct CompiledUserRegex {
    engine: Engine,
    pattern: String,
    flags: String,
    /// 捕获组个数（不含整个匹配的 0 组）。
    capture_group_count: usize,
    /// 各组名，索引与组号一致，0 组恒为 `None`。
    capture_names: Vec<Option<String>>,
}

impl fmt::Debug for CompiledUserRegex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompiledUserRegex")
            .field("engine_kind", &self.engine_kind())
            .field("pattern", &self.pattern)
            .field("flags", &self.flags)
            .field("capture_group_count", &self.capture_group_count)
            .finish()
    }
}

impl CompiledUserRegex {
    /// 实际引擎种类。
    pub fn engine_kind(&self) -> EngineKind {
        match self.engine {
            Engine::Linear(_) => EngineKind::Linear,
            Engine::Backtracking(_) => EngineKind::Backtracking,
        }
    }

    /// 用户原始 pattern（未经垫片预处理）。
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// 用户原始 flags。
    pub fn flags(&self) -> &str {
        &self.flags
    }

    /// 捕获组个数（不含 0 组）。
    pub fn capture_group_count(&self) -> usize {
        self.capture_group_count
    }

    /// 全量替换，默认超时 [`DEFAULT_TIMEOUT`]。等价于自由函数 [`replace_all`]。
    pub fn replace_all(&self, text: &str, replacement: &str) -> Result<String, RegexShimError> {
        replace_all(self, text, replacement)
    }

    /// 全量替换并统计命中数（单遍完成），默认超时 [`DEFAULT_TIMEOUT`]。
    pub fn replace_all_with_hits(
        &self,
        text: &str,
        replacement: &str,
    ) -> Result<(String, usize), RegexShimError> {
        replace_all_with_hits(self, text, replacement)
    }

    /// 统计非重叠匹配数（回溯引擎带默认超时 [`DEFAULT_TIMEOUT`]）。
    pub fn count_matches(&self, text: &str) -> Result<usize, RegexShimError> {
        count_matches(self, text)
    }

    /// 全量替换，自定义超时（仅对回溯引擎生效）。
    pub fn replace_all_with_timeout(
        &self,
        text: &str,
        replacement: &str,
        timeout: Duration,
    ) -> Result<String, RegexShimError> {
        replace_all_with_timeout(self, text, replacement, timeout)
    }
}

#[derive(Default, Clone, Copy)]
struct Flags {
    i: bool,
    m: bool,
    s: bool,
}

fn parse_flags(flags: &str) -> Result<Flags, RegexShimError> {
    let mut parsed = Flags::default();
    for c in flags.chars() {
        match c {
            'i' => parsed.i = true,
            'm' => parsed.m = true,
            's' => parsed.s = true,
            other => {
                return Err(RegexShimError::InvalidFlags {
                    detail: format!("不支持的标志位 '{other}'，仅支持 i（忽略大小写）、m（多行）、s（. 匹配换行）"),
                });
            }
        }
    }
    Ok(parsed)
}

/// 编译用户正则：先线性引擎，失败落回溯引擎。
///
/// 空 pattern 在垫片层合法（与 Python 一致）；原版路由层「正则表达式不能为空」
/// 的校验由接入方保留。flags 重复字符（如 `ii`）容忍，与原版逐字解析一致。
pub fn compile(pattern: &str, flags: &str) -> Result<CompiledUserRegex, RegexShimError> {
    let pattern_chars = pattern.chars().count();
    if pattern_chars > MAX_PATTERN_CHARS {
        return Err(RegexShimError::PatternTooLong {
            limit: MAX_PATTERN_CHARS,
            actual: pattern_chars,
        });
    }
    let parsed_flags = parse_flags(flags)?;
    let preprocessed = preprocess_pattern(pattern)?;
    let processed = preprocessed.pattern;

    // 线性引擎优先：能编译即走线性时间，timeout 不再是防线。
    // 例外：占有量词在 regex crate 中会被当嵌套量词静默改义，必须跳过线性引擎。
    let linear_err = if preprocessed.force_backtracking {
        None
    } else {
        let linear = regex::RegexBuilder::new(&processed)
            .case_insensitive(parsed_flags.i)
            .multi_line(parsed_flags.m)
            .dot_matches_new_line(parsed_flags.s)
            .size_limit(COMPILED_SIZE_LIMIT)
            .build();
        match linear {
            Ok(re) => {
                let capture_names: Vec<Option<String>> = re
                    .capture_names()
                    .map(|name| name.map(str::to_owned))
                    .collect();
                return Ok(CompiledUserRegex {
                    capture_group_count: re.captures_len().saturating_sub(1),
                    capture_names,
                    engine: Engine::Linear(re),
                    pattern: pattern.to_owned(),
                    flags: flags.to_owned(),
                });
            }
            Err(e) => Some(e),
        }
    };

    // 回溯引擎兜底：fancy-regex 0.14 的 builder 无 multi_line/dot_matches_new_line，
    // flags 统一以 (?ims) 前缀注入（其解析器支持内联标志组，已实测与环视共存）。
    let mut flag_prefix = String::new();
    if parsed_flags.i || parsed_flags.m || parsed_flags.s {
        flag_prefix.push_str("(?");
        if parsed_flags.i {
            flag_prefix.push('i');
        }
        if parsed_flags.m {
            flag_prefix.push('m');
        }
        if parsed_flags.s {
            flag_prefix.push('s');
        }
        flag_prefix.push(')');
    }
    let fancy_pattern = format!("{flag_prefix}{processed}");
    let fancy = fancy_regex::RegexBuilder::new(&fancy_pattern)
        .backtrack_limit(BACKTRACK_LIMIT)
        .delegate_size_limit(COMPILED_SIZE_LIMIT)
        .build();
    match fancy {
        Ok(re) => {
            let capture_names: Vec<Option<String>> = re
                .capture_names()
                .map(|name| name.map(str::to_owned))
                .collect();
            Ok(CompiledUserRegex {
                capture_group_count: re.captures_len().saturating_sub(1),
                capture_names,
                engine: Engine::Backtracking(re),
                pattern: pattern.to_owned(),
                flags: flags.to_owned(),
            })
        }
        Err(fancy_err) => Err(RegexShimError::InvalidPattern {
            detail: match &linear_err {
                Some(linear_err) => format!(
                    "线性引擎：{}；回溯引擎：{}",
                    truncate_detail(&linear_err.to_string()),
                    truncate_detail(&fancy_err.to_string())
                ),
                None => format!(
                    "含占有量词，仅回溯引擎可处理：{}",
                    truncate_detail(&fancy_err.to_string())
                ),
            },
        }),
    }
}

fn truncate_detail(detail: &str) -> String {
    // 引擎错误含多行定位图，压成一行并截断，避免单台 error 过长。
    let one_line: String = detail
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if one_line.chars().count() > 300 {
        let truncated: String = one_line.chars().take(300).collect();
        format!("{truncated}…")
    } else {
        one_line
    }
}

struct Preprocessed {
    pattern: String,
    /// 检出占有量词时为 true：regex crate 会静默改义，必须直走 fancy-regex。
    force_backtracking: bool,
}

/// pattern 预处理：`\Z`→`\z` 转换 + Python 独有构造拦截 + 占有量词检出。
///
/// 扫描时跟踪字符类嵌套深度与转义，避免误伤 `[(?=]`、`\\Z` 这类字面量；
/// 宁可漏检交给引擎报错，也不要误拒合法 pattern。已知盲区：`(?x)` 详细模式
/// 下的注释段、`(?#...)` 内部（本身即拦截对象）中的构造可能误判，属边角情形。
fn preprocess_pattern(pattern: &str) -> Result<Preprocessed, RegexShimError> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len());
    let mut i = 0usize;
    let mut class_depth = 0usize;
    // 刚进入字符类时首字符为 ']' 应视为字面量（[]a] / [^]a]）。
    let mut class_just_opened = false;
    // 上一个 token 是否为量词（* + ? 或 {n,m}），用于检出占有量词的尾随 '+'。
    let mut prev_was_quantifier = false;
    let mut force_backtracking = false;

    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                let next = chars.get(i + 1).copied();
                match next {
                    None => {
                        out.push('\\');
                        i += 1;
                    }
                    Some('h') | Some('H') => {
                        return Err(unsupported(
                            "\\h/\\H 在 Python 中是水平空白类，与 Rust 引擎的十六进制数字语义冲突",
                        ));
                    }
                    Some('v') | Some('V') => {
                        return Err(unsupported(
                            "\\v/\\V 在 Python 中是垂直空白类，Rust 引擎无等价语义",
                        ));
                    }
                    Some('Q') => {
                        return Err(unsupported("\\Q...\\E 字面引用"));
                    }
                    Some('Z') if class_depth == 0 => {
                        out.push_str("\\z");
                        i += 2;
                    }
                    Some(escaped) => {
                        out.push('\\');
                        out.push(escaped);
                        i += 2;
                    }
                }
                class_just_opened = false;
                prev_was_quantifier = false;
            }
            '[' => {
                class_depth += 1;
                class_just_opened = true;
                out.push(c);
                i += 1;
                prev_was_quantifier = false;
            }
            ']' if class_depth > 0 && !class_just_opened => {
                class_depth -= 1;
                out.push(c);
                i += 1;
                prev_was_quantifier = false;
            }
            '^' if class_just_opened => {
                // [^]a] 中 ^ 后的 ] 仍是字面量，保持 just_opened。
                out.push(c);
                i += 1;
                prev_was_quantifier = false;
            }
            '(' if class_depth == 0 => {
                check_group_construct(&chars, i)?;
                out.push(c);
                i += 1;
                class_just_opened = false;
                prev_was_quantifier = false;
            }
            '{' if class_depth == 0 => {
                check_fuzzy_quantifier(&chars, i)?;
                // 合法 {n} / {n,} / {n,m} 量词整体消费，其后 '+' 即占有标记；
                // 否则 '{' 是字面量。
                match scan_brace_quantifier(&chars, i) {
                    Some(end) => {
                        out.extend(&chars[i..=end]);
                        i = end + 1;
                        prev_was_quantifier = true;
                    }
                    None => {
                        out.push(c);
                        i += 1;
                        prev_was_quantifier = false;
                    }
                }
                class_just_opened = false;
            }
            '*' | '+' | '?' if class_depth == 0 => {
                if c == '+' && prev_was_quantifier {
                    // 量词后紧跟 '+' = 占有量词（a*+ / a++ / a?+ / a{2,3}+）。
                    force_backtracking = true;
                }
                out.push(c);
                i += 1;
                class_just_opened = false;
                // '(?' 是组语法不是量词；其余 * + ? 均为量词（含 lazy 标记，
                // a*? 后再跟 '+' 交 fancy 判定合法性）。
                prev_was_quantifier = !(c == '?' && i >= 2 && chars[i - 2] == '(');
            }
            _ => {
                out.push(c);
                i += 1;
                class_just_opened = false;
                prev_was_quantifier = false;
            }
        }
    }
    Ok(Preprocessed {
        pattern: out,
        force_backtracking,
    })
}

/// 若 `chars[start..]` 以合法 `{n}`/`{n,}`/`{n,m}` 开头，返回闭合 `}` 的下标。
fn scan_brace_quantifier(chars: &[char], start: usize) -> Option<usize> {
    let mut j = start + 1;
    let digits_start = j;
    while chars.get(j).is_some_and(|c| c.is_ascii_digit()) {
        j += 1;
    }
    if j == digits_start {
        return None;
    }
    if chars.get(j) == Some(&',') {
        j += 1;
        while chars.get(j).is_some_and(|c| c.is_ascii_digit()) {
            j += 1;
        }
    }
    if chars.get(j) == Some(&'}') {
        Some(j)
    } else {
        None
    }
}

fn unsupported(detail: &str) -> RegexShimError {
    RegexShimError::Unsupported {
        detail: detail.to_owned(),
    }
}

/// 拦截 `(?#注释)`、递归/子程序调用、`(?e)`/`(?f)` 标志组。
fn check_group_construct(chars: &[char], start: usize) -> Result<(), RegexShimError> {
    // chars[start] == '('
    if chars.get(start + 1) != Some(&'?') {
        return Ok(());
    }
    match chars.get(start + 2) {
        Some('#') => Err(unsupported("(?#...) 注释组")),
        Some('&') => Err(unsupported("(?&name) 子程序调用")),
        Some('R') if chars.get(start + 3) == Some(&')') => Err(unsupported("(?R) 递归")),
        Some('P') if chars.get(start + 3) == Some(&'>') => Err(unsupported("(?P>name) 子程序调用")),
        Some(c) if c.is_ascii_digit() || *c == '+' => {
            // (?1) / (?+1) 子程序调用；(?(1)...) 条件组第三字符是 '('，不误伤。
            let mut j = start + 2;
            if chars.get(j) == Some(&'+') {
                j += 1;
            }
            while chars.get(j).is_some_and(|d| d.is_ascii_digit()) {
                j += 1;
            }
            if chars.get(j) == Some(&')') {
                Err(unsupported("(?N) 子程序调用"))
            } else {
                Ok(())
            }
        }
        _ => {
            // (?flags) / (?flags:...) 中含 e（模糊）或 f（全折叠）→ Python 独有。
            // (?P<name>)、(?<name>)、(?=...) 等第三字符后非标志串，不误伤。
            let mut j = start + 2;
            let mut has_e_or_f = false;
            while let Some(c) = chars.get(j) {
                if c.is_ascii_alphabetic() || *c == '-' {
                    if *c == 'e' || *c == 'f' {
                        has_e_or_f = true;
                    }
                    j += 1;
                } else {
                    break;
                }
            }
            if has_e_or_f && matches!(chars.get(j), Some(')') | Some(':')) {
                Err(unsupported("(?e) 模糊匹配 / (?f) 全大小写折叠标志"))
            } else {
                Ok(())
            }
        }
    }
}

/// 拦截模糊量词 `{e<=1}`、`{i<=1}`、`{d<=1}`、`{s<=1}`（含 >=/==/</> 变体）。
/// 不拦截的话 Rust 会把 `{e<=1}` 当字面量，静默改义。
fn check_fuzzy_quantifier(chars: &[char], start: usize) -> Result<(), RegexShimError> {
    // chars[start] == '{'
    if matches!(
        chars.get(start + 1),
        Some('e') | Some('i') | Some('d') | Some('s')
    ) {
        let rest: String = chars.iter().skip(start + 2).take(2).collect();
        if rest.starts_with("<=")
            || rest.starts_with(">=")
            || rest.starts_with("==")
            || rest.starts_with('<')
            || rest.starts_with('>')
        {
            return Err(unsupported("模糊匹配量词 {e<=N} 等"));
        }
    }
    Ok(())
}

/// Python 替换模板 → Rust `$` 语法转换，并按已编译组信息校验组引用。
///
/// 规则（与 Python `re`/`regex` 模板语义对拍，歧义处理明确如下）：
/// - `\1`–`\9` → `${1}` 等；其后紧跟数字时**无条件按两位数解析组号**
///   （`\10` 是组 10 而非组 1 加字面 `0`，组不存在即报错——与 Python 实测
///   一致）；要表达「组 1 + 字面 0」须写 `\g<1>0`。
/// - `\g<name>` → `${name}`，`\g<数字>` → `${数字}`，`\g<0>` 为整个匹配；
///   `\g<1>0` 无歧义。相对引用 `\g<-1>` 不支持，报错。
/// - `\0` → `${0}`（整个匹配，有意偏离 Python 的 NUL 语义，见模块头）。
/// - `\\` → 字面反斜杠；`\n`/`\r`/`\t`/`\a`/`\f`/`\v` → 对应控制字符；
///   `\` + 标点 → 该标点字面量；`\` + 其它字母 → 报错（对齐 Python
///   bad escape）；末尾孤立 `\` → 报错。
/// - 字面 `$` → `$$`（Python 中 `$1` 是字面文本，不是组引用）。
/// - 组号/组名不存在 → [`RegexShimError::ReplacementInvalid`]
///   （对齐 Python 的 invalid group reference / unknown group name）。
pub fn convert_replacement(
    replacement: &str,
    capture_group_count: usize,
    capture_names: &[Option<String>],
) -> Result<String, RegexShimError> {
    let chars: Vec<char> = replacement.chars().collect();
    let mut out = String::with_capacity(replacement.len());
    let mut i = 0usize;

    let invalid = |detail: String| RegexShimError::ReplacementInvalid { detail };

    while i < chars.len() {
        let c = chars[i];
        match c {
            '$' => {
                out.push_str("$$");
                i += 1;
            }
            '\\' => {
                let Some(&next) = chars.get(i + 1) else {
                    return Err(invalid("末尾有孤立的反斜杠".to_owned()));
                };
                match next {
                    '\\' => {
                        out.push('\\');
                        i += 2;
                    }
                    'n' => {
                        out.push('\n');
                        i += 2;
                    }
                    'r' => {
                        out.push('\r');
                        i += 2;
                    }
                    't' => {
                        out.push('\t');
                        i += 2;
                    }
                    'a' => {
                        out.push('\u{7}');
                        i += 2;
                    }
                    'f' => {
                        out.push('\u{c}');
                        i += 2;
                    }
                    'v' => {
                        out.push('\u{b}');
                        i += 2;
                    }
                    '0' => {
                        out.push_str("${0}");
                        i += 2;
                    }
                    '1'..='9' => {
                        // 两位数无条件解析（对齐 Python）：\10 = 组10。
                        let mut group = next as usize - '0' as usize;
                        let mut consumed = 2;
                        if let Some(&second) = chars.get(i + 2) {
                            if second.is_ascii_digit() {
                                group = group * 10 + (second as usize - '0' as usize);
                                consumed = 3;
                            }
                        }
                        if group > capture_group_count {
                            return Err(invalid(format!(
                                "引用了不存在的捕获组 \\{group}（pattern 共 {capture_group_count} 组），如需组后跟字面数字请用 \\g<组号>数字"
                            )));
                        }
                        out.push_str(&format!("${{{group}}}"));
                        i += consumed;
                    }
                    'g' => {
                        if chars.get(i + 2) != Some(&'<') {
                            return Err(invalid(
                                "\\g 后缺少 <组名>，应写 \\g<name> 或 \\g<组号>".to_owned(),
                            ));
                        }
                        let mut j = i + 3;
                        let mut name = String::new();
                        while let Some(&ch) = chars.get(j) {
                            if ch == '>' {
                                break;
                            }
                            name.push(ch);
                            j += 1;
                        }
                        if chars.get(j) != Some(&'>') {
                            return Err(invalid("\\g<...> 缺少闭合的 >".to_owned()));
                        }
                        if name.is_empty() {
                            return Err(invalid("\\g<> 中缺少组名或组号".to_owned()));
                        }
                        if name.starts_with('-') {
                            return Err(invalid(format!(
                                "不支持相对组引用 \\g<{name}>，请用绝对组号或组名"
                            )));
                        }
                        if name.chars().all(|ch| ch.is_ascii_digit()) {
                            let group: usize = name
                                .parse()
                                .map_err(|_| invalid(format!("组号 \\g<{name}> 过大")))?;
                            if group > capture_group_count {
                                return Err(invalid(format!(
                                    "引用了不存在的捕获组 \\g<{group}>（pattern 共 {capture_group_count} 组）"
                                )));
                            }
                            out.push_str(&format!("${{{group}}}"));
                        } else {
                            if !capture_names
                                .iter()
                                .any(|n| n.as_deref() == Some(name.as_str()))
                            {
                                return Err(invalid(format!("引用了不存在的命名组 \\g<{name}>")));
                            }
                            out.push_str(&format!("${{{name}}}"));
                        }
                        i = j + 1;
                    }
                    other if other.is_alphabetic() => {
                        return Err(invalid(format!(
                            "未知转义 \\{other}（替换中仅支持 \\\\、\\1-\\9、\\g<组>、\\n/\\r/\\t 等）"
                        )));
                    }
                    other => {
                        // \ + 标点：按字面字符处理（$ 需再转义为 $$）。
                        if other == '$' {
                            out.push_str("$$");
                        } else {
                            out.push(other);
                        }
                        i += 2;
                    }
                }
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    Ok(out)
}

/// 统计非重叠匹配数（默认超时 [`DEFAULT_TIMEOUT`]）。
pub fn count_matches(compiled: &CompiledUserRegex, text: &str) -> Result<usize, RegexShimError> {
    count_matches_with_timeout(compiled, text, DEFAULT_TIMEOUT)
}

fn count_matches_with_timeout(
    compiled: &CompiledUserRegex,
    text: &str,
    timeout: Duration,
) -> Result<usize, RegexShimError> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(RegexShimError::TextTooLong {
            limit: MAX_TEXT_BYTES,
            actual: text.len(),
        });
    }
    match &compiled.engine {
        Engine::Linear(re) => Ok(re.find_iter(text).count()),
        Engine::Backtracking(re) => {
            let deadline = Instant::now() + timeout;
            // 满额时在超时预算内有界等待空位；等不到再返回 Timeout（与超时/回溯超限同属执行资源保护，非语法不支持）。
            let guard = FancyThreadGuard::try_acquire(timeout)
                .ok_or(RegexShimError::Timeout { limit: timeout })?;
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or(RegexShimError::Timeout { limit: timeout })?;
            let re = re.clone();
            let owned_text = text.to_owned();
            let (tx, rx) = mpsc::channel::<Result<usize, FancyExecError>>();
            std::thread::Builder::new()
                .name("regex-shim-fancy".to_owned())
                .spawn(move || {
                    let _guard = guard;
                    let result = (|| -> Result<usize, FancyExecError> {
                        let mut count = 0usize;
                        for m in re.find_iter(&owned_text) {
                            if Instant::now() > deadline {
                                return Err(FancyExecError::Timeout);
                            }
                            let _ = m.map_err(FancyExecError::Fancy)?;
                            count += 1;
                        }
                        Ok(count)
                    })();
                    let _ = tx.send(result);
                })
                .map_err(|e| RegexShimError::Unsupported {
                    detail: format!("无法启动正则执行线程：{e}"),
                })?;
            match rx.recv_timeout(remaining) {
                Ok(Ok(count)) => Ok(count),
                Ok(Err(FancyExecError::Timeout)) => Err(RegexShimError::Timeout { limit: timeout }),
                Ok(Err(FancyExecError::OutputTooLong { limit, actual })) => {
                    Err(RegexShimError::OutputTooLong { limit, actual })
                }
                Ok(Err(FancyExecError::Fancy(err))) => Err(map_fancy_error(err, timeout)),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    Err(RegexShimError::Timeout { limit: timeout })
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => Err(RegexShimError::Unsupported {
                    detail: "正则执行线程异常终止".to_owned(),
                }),
            }
        }
    }
}

/// 全量替换（默认超时 [`DEFAULT_TIMEOUT`]）。
pub fn replace_all(
    compiled: &CompiledUserRegex,
    text: &str,
    replacement: &str,
) -> Result<String, RegexShimError> {
    replace_all_with_timeout(compiled, text, replacement, DEFAULT_TIMEOUT)
}

/// 全量替换并统计命中数（单遍，默认超时 [`DEFAULT_TIMEOUT`]）。
pub fn replace_all_with_hits(
    compiled: &CompiledUserRegex,
    text: &str,
    replacement: &str,
) -> Result<(String, usize), RegexShimError> {
    replace_all_with_hits_and_timeout(compiled, text, replacement, DEFAULT_TIMEOUT)
}

/// 全量替换，自定义超时。
///
/// 线性引擎路径忽略 `timeout`（线性时间，无需隔离，也避免大文本拷贝）；
/// 回溯引擎路径把文本拷贝一份（≤[`MAX_TEXT_BYTES`]）移入独立线程执行，
/// `recv_timeout` 到期返回 [`RegexShimError::Timeout`] 且不产出部分结果。
/// 两路径均受 [`MAX_OUTPUT_BYTES`] 上限保护，超限时立即中止并返回
/// [`RegexShimError::OutputTooLong`]，避免内存放大 OOM。
/// 注意：Rust 无法强杀线程，超时后该线程仍会跑到回溯上限或自然结束才退出
/// （回溯上限封顶其 CPU 消耗）；批量场景下多个超时线程可短暂并存，
/// 接入方应限制并发的 fancy 替换数。
pub fn replace_all_with_timeout(
    compiled: &CompiledUserRegex,
    text: &str,
    replacement: &str,
    timeout: Duration,
) -> Result<String, RegexShimError> {
    replace_all_with_hits_and_timeout(compiled, text, replacement, timeout).map(|(s, _)| s)
}

enum FancyExecError {
    Fancy(fancy_regex::Error),
    OutputTooLong { limit: usize, actual: usize },
    Timeout,
}

fn map_fancy_error(err: fancy_regex::Error, timeout: Duration) -> RegexShimError {
    match err {
        fancy_regex::Error::RuntimeError(fancy_regex::RuntimeError::BacktrackLimitExceeded) => {
            RegexShimError::Timeout { limit: timeout }
        }
        fancy_regex::Error::RuntimeError(fancy_regex::RuntimeError::StackOverflow) => {
            RegexShimError::Unsupported {
                detail: "正则回溯栈溢出，pattern 嵌套或重复过于复杂".to_owned(),
            }
        }
        other => RegexShimError::Unsupported {
            detail: format!("回溯引擎执行失败：{}", truncate_detail(&other.to_string())),
        },
    }
}

/// 计算单次匹配按 `rust_replacement`（经 [`convert_replacement`] 产出，
/// 仅含 `$$` 与 `${group}`）展开后的字节数，用于在 `expand` 分配前拦截 OOM。
fn estimate_expanded_len<F>(rust_replacement: &str, group_len: F) -> usize
where
    F: Fn(&str) -> usize,
{
    let bytes = rust_replacement.as_bytes();
    let mut i = 0usize;
    let mut total = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'$' {
                total = total.saturating_add(1);
                i += 2;
                continue;
            }
            if bytes[i + 1] == b'{' {
                if let Some(rel_end) = rust_replacement[i + 2..].find('}') {
                    let key = &rust_replacement[i + 2..i + 2 + rel_end];
                    total = total.saturating_add(group_len(key));
                    i = i + 2 + rel_end + 1;
                    continue;
                }
            }
        }
        total = total.saturating_add(1);
        i += 1;
    }
    total
}

fn replace_all_linear_bounded(
    re: &regex::Regex,
    text: &str,
    rust_replacement: &str,
    max_output_bytes: usize,
) -> Result<(String, usize), RegexShimError> {
    let mut new = String::with_capacity(text.len().min(max_output_bytes));
    let mut last_match = 0usize;
    let mut hits = 0usize;
    let mut expand_bytes_total = 0usize;
    if !rust_replacement.contains('$') {
        for m in re.find_iter(text) {
            hits += 1;
            let prefix = &text[last_match..m.start()];
            let step_bytes = prefix.len().saturating_add(rust_replacement.len());
            expand_bytes_total = expand_bytes_total.saturating_add(step_bytes);
            if expand_bytes_total > MAX_EXPAND_BYTES_TOTAL {
                return Err(RegexShimError::OutputTooLong {
                    limit: MAX_EXPAND_BYTES_TOTAL,
                    actual: expand_bytes_total,
                });
            }
            let projected = new.len().saturating_add(step_bytes);
            if projected > max_output_bytes {
                return Err(RegexShimError::OutputTooLong {
                    limit: max_output_bytes,
                    actual: projected,
                });
            }
            new.push_str(prefix);
            new.push_str(rust_replacement);
            last_match = m.end();
        }
    } else {
        // 无子组的空匹配每次展开结果相同。仍逐次计入模板字节预算。
        let mut empty_len = None;
        for cap in re.captures_iter(text) {
            hits += 1;
            let m = cap.get(0).unwrap();
            let prefix = &text[last_match..m.start()];
            // 至少按模板长度计入展开预算，防空匹配 + 零展开超长模板（如大量 \0）
            // 输出不增长、绕过 max_output_bytes 而在循环中反复扫描模板打满 CPU。
            let min_step = prefix.len().saturating_add(rust_replacement.len());
            if expand_bytes_total.saturating_add(min_step) > MAX_EXPAND_BYTES_TOTAL {
                return Err(RegexShimError::OutputTooLong {
                    limit: MAX_EXPAND_BYTES_TOTAL,
                    actual: expand_bytes_total.saturating_add(min_step),
                });
            }
            let empty_only = cap.len() == 1 && m.start() == m.end();
            let exp_len = if empty_only {
                *empty_len.get_or_insert_with(|| estimate_expanded_len(rust_replacement, |_| 0))
            } else {
                estimate_expanded_len(rust_replacement, |key| {
                    if key.bytes().all(|b| b.is_ascii_digit()) {
                        key.parse::<usize>()
                            .ok()
                            .and_then(|idx| cap.get(idx))
                            .map(|g| g.as_str().len())
                            .unwrap_or(0)
                    } else {
                        cap.name(key).map(|g| g.as_str().len()).unwrap_or(0)
                    }
                })
            };
            let step_bytes = prefix
                .len()
                .saturating_add(exp_len.max(rust_replacement.len()));
            expand_bytes_total = expand_bytes_total.saturating_add(step_bytes);
            if expand_bytes_total > MAX_EXPAND_BYTES_TOTAL {
                return Err(RegexShimError::OutputTooLong {
                    limit: MAX_EXPAND_BYTES_TOTAL,
                    actual: expand_bytes_total,
                });
            }
            let projected = new
                .len()
                .saturating_add(prefix.len())
                .saturating_add(exp_len);
            if projected > max_output_bytes {
                return Err(RegexShimError::OutputTooLong {
                    limit: max_output_bytes,
                    actual: projected,
                });
            }
            new.push_str(prefix);
            if !empty_only || exp_len != 0 {
                cap.expand(rust_replacement, &mut new);
            }
            if new.len() > max_output_bytes {
                return Err(RegexShimError::OutputTooLong {
                    limit: max_output_bytes,
                    actual: new.len(),
                });
            }
            last_match = m.end();
        }
    }
    let tail = &text[last_match..];
    let final_len = new.len().saturating_add(tail.len());
    if final_len > max_output_bytes {
        return Err(RegexShimError::OutputTooLong {
            limit: max_output_bytes,
            actual: final_len,
        });
    }
    new.push_str(tail);
    Ok((new, hits))
}

fn replace_all_backtracking_bounded(
    re: &fancy_regex::Regex,
    text: &str,
    rust_replacement: &str,
    max_output_bytes: usize,
    deadline: Instant,
) -> Result<(String, usize), FancyExecError> {
    let mut new = String::with_capacity(text.len().min(max_output_bytes));
    let mut last_match = 0usize;
    let mut hits = 0usize;
    let mut expand_bytes_total = 0usize;
    if !rust_replacement.contains('$') {
        for m in re.find_iter(text) {
            if Instant::now() > deadline {
                return Err(FancyExecError::Timeout);
            }
            let m = m.map_err(FancyExecError::Fancy)?;
            hits += 1;
            let prefix = &text[last_match..m.start()];
            let step_bytes = prefix.len().saturating_add(rust_replacement.len());
            expand_bytes_total = expand_bytes_total.saturating_add(step_bytes);
            if expand_bytes_total > MAX_EXPAND_BYTES_TOTAL {
                return Err(FancyExecError::OutputTooLong {
                    limit: MAX_EXPAND_BYTES_TOTAL,
                    actual: expand_bytes_total,
                });
            }
            let projected = new.len().saturating_add(step_bytes);
            if projected > max_output_bytes {
                return Err(FancyExecError::OutputTooLong {
                    limit: max_output_bytes,
                    actual: projected,
                });
            }
            new.push_str(prefix);
            new.push_str(rust_replacement);
            last_match = m.end();
        }
    } else {
        // 无子组的空匹配每次展开结果相同。仍逐次计入模板字节预算。
        let mut empty_len = None;
        for cap in re.captures_iter(text) {
            if Instant::now() > deadline {
                return Err(FancyExecError::Timeout);
            }
            let cap = cap.map_err(FancyExecError::Fancy)?;
            hits += 1;
            let m = cap.get(0).unwrap();
            let prefix = &text[last_match..m.start()];
            let min_step = prefix.len().saturating_add(rust_replacement.len());
            if expand_bytes_total.saturating_add(min_step) > MAX_EXPAND_BYTES_TOTAL {
                return Err(FancyExecError::OutputTooLong {
                    limit: MAX_EXPAND_BYTES_TOTAL,
                    actual: expand_bytes_total.saturating_add(min_step),
                });
            }
            let empty_only = cap.len() == 1 && m.start() == m.end();
            let exp_len = if empty_only {
                *empty_len.get_or_insert_with(|| estimate_expanded_len(rust_replacement, |_| 0))
            } else {
                estimate_expanded_len(rust_replacement, |key| {
                    if key.bytes().all(|b| b.is_ascii_digit()) {
                        key.parse::<usize>()
                            .ok()
                            .and_then(|idx| cap.get(idx))
                            .map(|g| g.as_str().len())
                            .unwrap_or(0)
                    } else {
                        cap.name(key).map(|g| g.as_str().len()).unwrap_or(0)
                    }
                })
            };
            let step_bytes = prefix
                .len()
                .saturating_add(exp_len.max(rust_replacement.len()));
            expand_bytes_total = expand_bytes_total.saturating_add(step_bytes);
            if expand_bytes_total > MAX_EXPAND_BYTES_TOTAL {
                return Err(FancyExecError::OutputTooLong {
                    limit: MAX_EXPAND_BYTES_TOTAL,
                    actual: expand_bytes_total,
                });
            }
            let projected = new
                .len()
                .saturating_add(prefix.len())
                .saturating_add(exp_len);
            if projected > max_output_bytes {
                return Err(FancyExecError::OutputTooLong {
                    limit: max_output_bytes,
                    actual: projected,
                });
            }
            new.push_str(prefix);
            if !empty_only || exp_len != 0 {
                cap.expand(rust_replacement, &mut new);
            }
            if new.len() > max_output_bytes {
                return Err(FancyExecError::OutputTooLong {
                    limit: max_output_bytes,
                    actual: new.len(),
                });
            }
            last_match = m.end();
        }
    }
    let tail = &text[last_match..];
    let final_len = new.len().saturating_add(tail.len());
    if final_len > max_output_bytes {
        return Err(FancyExecError::OutputTooLong {
            limit: max_output_bytes,
            actual: final_len,
        });
    }
    new.push_str(tail);
    Ok((new, hits))
}

/// 全量替换并统计命中数，自定义超时（单遍 + [`MAX_OUTPUT_BYTES`] 上限保护）。
pub fn replace_all_with_hits_and_timeout(
    compiled: &CompiledUserRegex,
    text: &str,
    replacement: &str,
    timeout: Duration,
) -> Result<(String, usize), RegexShimError> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(RegexShimError::TextTooLong {
            limit: MAX_TEXT_BYTES,
            actual: text.len(),
        });
    }
    let replacement_chars = replacement.chars().count();
    if replacement_chars > MAX_REPLACEMENT_CHARS {
        return Err(RegexShimError::ReplacementTooLong {
            limit: MAX_REPLACEMENT_CHARS,
            actual: replacement_chars,
        });
    }
    let rust_replacement = convert_replacement(
        replacement,
        compiled.capture_group_count,
        &compiled.capture_names,
    )?;

    match &compiled.engine {
        Engine::Linear(re) => {
            replace_all_linear_bounded(re, text, rust_replacement.as_str(), MAX_OUTPUT_BYTES)
        }
        Engine::Backtracking(re) => {
            let deadline = Instant::now() + timeout;
            // 满额时在超时预算内有界等待空位；等不到再返回 Timeout（与超时/回溯超限同属执行资源保护，非语法不支持）。
            let guard = FancyThreadGuard::try_acquire(timeout)
                .ok_or(RegexShimError::Timeout { limit: timeout })?;
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or(RegexShimError::Timeout { limit: timeout })?;
            let re = re.clone();
            let owned_text = text.to_owned();
            let (tx, rx) = mpsc::channel::<Result<(String, usize), FancyExecError>>();
            std::thread::Builder::new()
                .name("regex-shim-fancy".to_owned())
                .spawn(move || {
                    let _guard = guard;
                    let result = replace_all_backtracking_bounded(
                        &re,
                        &owned_text,
                        rust_replacement.as_str(),
                        MAX_OUTPUT_BYTES,
                        deadline,
                    );
                    // 接收端已超时放弃时 send 失败属正常，忽略。
                    let _ = tx.send(result);
                })
                .map_err(|e| RegexShimError::Unsupported {
                    detail: format!("无法启动正则执行线程：{e}"),
                })?;
            match rx.recv_timeout(remaining) {
                Ok(Ok(pair)) => Ok(pair),
                Ok(Err(FancyExecError::Timeout)) => Err(RegexShimError::Timeout { limit: timeout }),
                Ok(Err(FancyExecError::OutputTooLong { limit, actual })) => {
                    Err(RegexShimError::OutputTooLong { limit, actual })
                }
                Ok(Err(FancyExecError::Fancy(err))) => Err(map_fancy_error(err, timeout)),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    Err(RegexShimError::Timeout { limit: timeout })
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => Err(RegexShimError::Unsupported {
                    detail: "正则执行线程异常终止".to_owned(),
                }),
            }
        }
    }
}
