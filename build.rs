//! 阶段3 C路：保证 rust-embed 的 `frontend/dist` 在编译期存在。
//!
//! - 前端已构建（dist/index.html 存在且非空）：什么都不做，嵌入真 UI。
//! - dist 缺失/为空（新克隆、未跑前端 build）：生成占位 index.html，
//!   使 `cargo build`/`cargo test` 不挂；占位页明示未构建，不冒充真 UI。
//!   之后跑前端 build（vite emptyOutDir）会清掉占位、产出真 dist，
//!   rerun-if-changed 保证下次 cargo build 重新嵌入。
//! - 不在 build.rs 里调 pnpm/npm（离线/交叉编译/CI 缓存都会被拖死，
//!   见 docs/frontend-deploy.md §2.6）；构建顺序由人/CI 按 README 执行：
//!   先 `cd frontend && pnpm install --frozen-lockfile && pnpm run build`，
//!   再 `cargo build --release`。

use std::path::PathBuf;

const PLACEHOLDER_INDEX: &str = "<!doctype html><html lang=\"zh-CN\"><head>\
<meta charset=\"utf-8\"><title>Board LAN Hub</title></head><body>\
<h1>Board LAN Hub</h1><p>UI 未构建（占位页）。先执行 \
<code>cd frontend &amp;&amp; pnpm install --frozen-lockfile &amp;&amp; pnpm run build</code>，\
再重新 <code>cargo build --release</code> 嵌入真 UI；\
或设置 BMSTATIC 指向已构建的 dist 目录后重启。</p></body></html>";

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dist = manifest.join("frontend").join("dist");
    let index = dist.join("index.html");

    // dist 内容变化（前端重 build）时重跑本脚本并重新嵌入。
    println!("cargo:rerun-if-changed={}", dist.display());
    println!("cargo:rerun-if-changed={}", index.display());

    let has_index = std::fs::metadata(&index)
        .map(|m| m.len() > 0)
        .unwrap_or(false);
    if has_index {
        // 占位页不得静默嵌入：每次构建都告警，直到前端真正 build 覆盖它。
        if let Ok(content) = std::fs::read_to_string(&index) {
            if content == PLACEHOLDER_INDEX {
                println!("cargo:warning=frontend/dist 仍是占位页（非真 UI），请先 pnpm run build 再 cargo build --release");
            }
        }
        return;
    }
    if let Err(e) = std::fs::create_dir_all(&dist) {
        // 无法创建时让 rust-embed 在编译期报清晰错误，不在此 panic 掩盖原因。
        println!("cargo:warning=无法创建 frontend/dist（{e}）；请先构建前端：cd frontend && pnpm install --frozen-lockfile && pnpm run build");
        return;
    }
    if let Err(e) = std::fs::write(&index, PLACEHOLDER_INDEX) {
        println!("cargo:warning=无法写入占位 frontend/dist/index.html（{e}）；请先构建前端：cd frontend && pnpm install --frozen-lockfile && pnpm run build");
        return;
    }
    println!("cargo:warning=frontend/dist 未构建，已生成占位 index.html（非真 UI）；发布前请先 pnpm run build 再 cargo build --release");
}
