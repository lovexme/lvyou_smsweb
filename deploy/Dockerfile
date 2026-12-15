# lvyou-smsweb (Rust) Dockerfile — 阶段3定稿，未实跑（本机无 docker，见
# deploy/README.md 验证清单）。构建上下文为仓库根：
#   docker build -f deploy/Dockerfile -t lovexme/lvyou-smsweb:5.5.0 .
# 三阶段：node 构建前端 -> rust 构建二进制 -> slim runtime（非 root）。
# 基础镜像已钉版本 tag；发布时再钉 digest（name:tag@sha256:...），
# digest 须在有网环境实取，本文不编造。
#
# 前端经 rust-embed 编译期嵌入单二进制（阶段3集成校准）：dist 只需在
# Rust 构建阶段就位，runtime 不拷 dist、不设 BMSTATIC。BMSTATIC 仍可
# 运行时覆盖外部目录（热替换 UI/调试逃生口）。
# 锁文件：frontend/pnpm-lock.yaml，pnpm 版本与 package.json
# packageManager 钉版一致（10.34.10），--frozen-lockfile。

# ---- 阶段1：前端构建 ----
FROM node:22-bookworm-slim AS frontend-builder
WORKDIR /build/frontend
RUN corepack enable && corepack prepare pnpm@10.34.10 --activate
COPY frontend/package.json frontend/pnpm-lock.yaml frontend/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY frontend/ ./
RUN pnpm run build

# ---- 阶段2：Rust 构建 ----
# builder 与 runtime 同为 bookworm，glibc 版本对齐，避免二进制跑不起来。
FROM rust:1-bookworm AS rust-builder
WORKDIR /build
COPY Cargo.toml Cargo.lock build.rs ./
COPY src/ ./src/
# dist 必须先于 cargo build 就位：rust-embed 编译期嵌入，顺序不可颠倒。
COPY --from=frontend-builder /build/frontend/dist ./frontend/dist
# --locked 锁依赖；--bin 只构建主程序，不把 mock-device 打进镜像。
# BuildKit cache mount 缓存 registry 与 target（需 BuildKit，现代默认开）。
ARG TARGETARCH
RUN --mount=type=cache,id=lvyou-cargo-registry-$TARGETARCH,target=/usr/local/cargo/registry \
    --mount=type=cache,id=lvyou-cargo-target-$TARGETARCH,target=/build/target \
    cargo build --release --locked --bin lvyou-smsweb-rust \
 && cp target/release/lvyou-smsweb-rust /tmp/lvyou-smsweb-rust \
 && strip /tmp/lvyou-smsweb-rust

# ---- 阶段3：runtime ----
FROM debian:bookworm-slim
# iproute2：扫描猜网段 exec `ip`（src/scan_routes.rs 固定 argv）；
# curl：healthcheck；ca-certificates：设备 HTTPS/外连校验。
# 不装 iputils-ping：设备 ping 是 HTTP /ctrl 命令，全仓无 ping exec。
RUN apt-get update && apt-get install -y --no-install-recommends \
      iproute2 ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*
# uid/gid 固定 1000：bind mount 数据目录时与宿主首个普通用户对齐方便；
# 用命名卷则无此顾虑。数据目录 0700，DB 文件后端自建 0600。
RUN groupadd --system --gid 1000 lvyou \
 && useradd --system --uid 1000 --gid 1000 \
      --home-dir /var/lib/lvyou-smsweb --shell /usr/sbin/nologin lvyou \
 && mkdir -p /var/lib/lvyou-smsweb \
 && chown lvyou:lvyou /var/lib/lvyou-smsweb \
 && chmod 0700 /var/lib/lvyou-smsweb
COPY --from=rust-builder /tmp/lvyou-smsweb-rust /usr/local/bin/lvyou-smsweb-rust
# 非敏感默认值可进镜像；BMUIPASS 绝不设默认——未设/默认口令后端拒绝启动，
# 运行时经 compose 的 deploy/.env（0600）注入，永不进镜像层/argv。
ENV BMDB=/var/lib/lvyou-smsweb/data.db \
    SERVER_PORT=8000
EXPOSE 8000
VOLUME ["/var/lib/lvyou-smsweb"]
HEALTHCHECK --interval=30s --timeout=10s --start-period=10s --retries=3 \
  CMD curl -fsS "http://127.0.0.1:${SERVER_PORT:-8000}/api/health" || exit 1
USER lvyou:lvyou
ENTRYPOINT ["/usr/local/bin/lvyou-smsweb-rust"]
