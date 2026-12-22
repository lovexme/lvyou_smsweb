#!/bin/sh
# lvyou-smsweb (Rust) 安装/原地升级脚本。
#
# 做什么：把已构建二进制 + unit + env 模板 + README/docs 装到 --prefix，
# 首次生成 0600 的 env（BMUIPASS 留空，新库支持网页设置），
# 升级时备份旧二进制、保留已有 env 与 data/ 不动。
# 不做什么：不建用户、不装包、不启用/启动 systemd 服务、不写
# /etc/systemd/system —— 这些命令在结尾打印，由 root 人工执行。
# 密码永不经 argv 传入（无 --ui-pass 之类参数），可用网页设置或预先写入 env 文件。
#
# 用法：
#   deploy/install.sh [--prefix /opt/lvyou-smsweb] [--binary PATH]
#                     [--static DIR] [--source DIR]
# 默认前缀为生产布局：程序 /opt/lvyou-smsweb、env /etc/lvyou-smsweb/env、
# 数据 /var/lib/lvyou-smsweb。自定义前缀为自包含布局（etc/、data/ 都在
# 前缀内），供临时目录验证与免 root 试装。
set -eu
umask 022

PREFIX=/opt/lvyou-smsweb
BINARY=
STATIC=
SOURCE=

usage() {
    echo "用法: $0 [--prefix DIR] [--binary PATH] [--static DIR] [--source DIR]" >&2
    echo "  --prefix  安装前缀（默认 /opt/lvyou-smsweb）" >&2
    echo "  --binary  已构建的 lvyou-smsweb-rust 二进制（默认取 source/target/release，再退 debug）" >&2
    echo "  --static  可选：外部前端 dist 覆盖内嵌 UI（默认用二进制内嵌前端）" >&2
    echo "  --source  仓库根（默认取本脚本上级目录）" >&2
}

while [ $# -gt 0 ]; do
    case $1 in
        --prefix) [ $# -ge 2 ] || { usage; exit 2; }; PREFIX=$2; shift 2 ;;
        --binary) [ $# -ge 2 ] || { usage; exit 2; }; BINARY=$2; shift 2 ;;
        --static) [ $# -ge 2 ] || { usage; exit 2; }; STATIC=$2; shift 2 ;;
        --source) [ $# -ge 2 ] || { usage; exit 2; }; SOURCE=$2; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "未知参数: $1" >&2; usage; exit 2 ;;
    esac
done

# 前缀校验：绝对路径、字符集受限（后续 sed 渲染 unit/env 才安全），
# 拒绝 .. 与根目录，防止误装/误渲染。
case $PREFIX in
    /*) ;;
    *) echo "错误: --prefix 必须是绝对路径: $PREFIX" >&2; exit 2 ;;
esac
case $PREFIX in
    /|*..*|*[!A-Za-z0-9/._-]*)
        echo "错误: --prefix 含非法字符或为根目录: $PREFIX" >&2; exit 2 ;;
esac
PREFIX=$(printf '%s' "$PREFIX" | sed 's:/*$::')
[ -n "$PREFIX" ] || { echo "错误: --prefix 为空" >&2; exit 2; }

if [ -z "$SOURCE" ]; then
    SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
    SOURCE=$(dirname -- "$SCRIPT_DIR")
fi
[ -d "$SOURCE" ] || { echo "错误: --source 不存在: $SOURCE" >&2; exit 1; }

if [ -z "$BINARY" ]; then
    if [ -f "$SOURCE/target/release/lvyou-smsweb-rust" ]; then
        BINARY=$SOURCE/target/release/lvyou-smsweb-rust
    elif [ -f "$SOURCE/target/debug/lvyou-smsweb-rust" ]; then
        BINARY=$SOURCE/target/debug/lvyou-smsweb-rust
        echo "警告: 未找到 release 二进制，使用 debug 构建（体积大、性能差，生产请先 cargo build --release）" >&2
    fi
fi
# 前端已内嵌二进制；--static 仅作热替换覆盖，不自动取 dist。

# ---- 文件齐全校验（原版 install.sh 漏拷模块必崩的修复点）----
# 任一缺失：全部列出后退出，此时尚未对前缀做任何修改。
MISSING=
check_file() {
    [ -f "$1" ] || MISSING="$MISSING
  $1"
}
if [ -n "$BINARY" ]; then check_file "$BINARY"; else
    MISSING="$MISSING
  二进制（--binary 未给且 target/release、target/debug 均无 lvyou-smsweb-rust）"
fi
check_file "$SOURCE/deploy/lvyou-smsweb.service"
check_file "$SOURCE/deploy/env.example"
check_file "$SOURCE/deploy/README.md"
check_file "$SOURCE/README.md"
check_file "$SOURCE/docs/frontend-deploy.md"
check_file "$SOURCE/docs/roadmap.md"
check_file "$SOURCE/docs/contract.md"
check_file "$SOURCE/docs/device-protocol.md"
if [ -n "$STATIC" ]; then check_file "$STATIC/index.html"; fi
if [ -n "$MISSING" ]; then
    echo "错误: 以下文件缺失，安装中止（未修改 $PREFIX）:$MISSING" >&2
    exit 1
fi
if [ ! -x "$BINARY" ]; then
    echo "错误: 二进制不可执行: $BINARY" >&2; exit 1
fi
# ELF 魔数粗检，防把脚本/文本误当二进制装上（不 exec 它：无 --version，
# 直接运行会起服务）。
MAGIC=$(head -c 4 "$BINARY" | od -An -tx1 | tr -d ' \n')
[ "$MAGIC" = "7f454c46" ] || echo "警告: $BINARY 不是 ELF 文件（魔数 $MAGIC），确认架构/文件无误" >&2

# ---- 布局 ----
if [ "$PREFIX" = "/opt/lvyou-smsweb" ]; then
    ENV_FILE=/etc/lvyou-smsweb/env
    DATA_DIR=/var/lib/lvyou-smsweb
    SYSTEM_LAYOUT=1
else
    ENV_FILE=$PREFIX/etc/env
    DATA_DIR=$PREFIX/data
    SYSTEM_LAYOUT=0
fi
BIN_DEST=$PREFIX/bin/lvyou-smsweb-rust
STATIC_DEST=$PREFIX/share/static
UNIT_DEST=$PREFIX/systemd/lvyou-smsweb.service

mkdir -p "$PREFIX/bin" "$PREFIX/share/docs" "$PREFIX/systemd" \
         "$(dirname -- "$ENV_FILE")" "$DATA_DIR"
chmod 0700 "$DATA_DIR"
if [ "$SYSTEM_LAYOUT" = 1 ]; then
    chmod 0755 "$(dirname -- "$ENV_FILE")"
else
    chmod 0700 "$(dirname -- "$ENV_FILE")"
fi

# ---- 二进制：升级备份旧版，原子替换；相同则跳过（幂等）----
BACKUP=
if [ -f "$BIN_DEST" ]; then
    if cmp -s "$BINARY" "$BIN_DEST"; then
        echo "二进制与已装版本相同，跳过替换"
    else
        BACKUP=$BIN_DEST.prev.$(date +%Y%m%d%H%M%S)
        cp -p "$BIN_DEST" "$BACKUP"
        echo "旧二进制已备份: $BACKUP"
    fi
fi
if [ ! -f "$BIN_DEST" ] || ! cmp -s "$BINARY" "$BIN_DEST"; then
    cp "$BINARY" "$BIN_DEST.new"
    chmod 0755 "$BIN_DEST.new"
    mv "$BIN_DEST.new" "$BIN_DEST"
    echo "已装二进制: $BIN_DEST"
fi

# ---- 文档与模板（覆盖更新，属程序文件）----
cp "$SOURCE/README.md" "$PREFIX/share/README.md"
cp "$SOURCE/deploy/README.md" "$PREFIX/share/deploy-README.md"
cp "$SOURCE/deploy/env.example" "$PREFIX/share/env.example"
for d in frontend-deploy roadmap contract device-protocol; do
    cp "$SOURCE/docs/$d.md" "$PREFIX/share/docs/$d.md"
done
chmod 0644 "$PREFIX/share/README.md" "$PREFIX/share/deploy-README.md" \
           "$PREFIX/share/env.example" "$PREFIX/share/docs/"*.md

# ---- 前端静态：整目录替换（先装 .new 再换名，失败不留半成品）----
if [ -n "$STATIC" ]; then
    rm -rf "$STATIC_DEST.new"
    mkdir -p "$STATIC_DEST.new"
    cp -R "$STATIC/." "$STATIC_DEST.new/"
    rm -rf "$STATIC_DEST.old"
    [ -d "$STATIC_DEST" ] && mv "$STATIC_DEST" "$STATIC_DEST.old"
    mv "$STATIC_DEST.new" "$STATIC_DEST"
    rm -rf "$STATIC_DEST.old"
    echo "已装前端静态: $STATIC_DEST"
else
    echo "前端使用二进制内嵌版（未给 --static 覆盖）"
fi

# ---- unit 渲染：默认布局即模板原文；自定义前缀替换三处路径并去掉
# StateDirectory（它固定指向 /var/lib，自定义布局用 ReadWritePaths）。----
if [ "$SYSTEM_LAYOUT" = 1 ]; then
    cp "$SOURCE/deploy/lvyou-smsweb.service" "$UNIT_DEST"
else
    sed -e "s|/opt/lvyou-smsweb|$PREFIX|g" \
        -e "s|/etc/lvyou-smsweb/env|$ENV_FILE|g" \
        -e "s|/var/lib/lvyou-smsweb|$DATA_DIR|g" \
        -e '/^StateDirectory/d' \
        "$SOURCE/deploy/lvyou-smsweb.service" > "$UNIT_DEST"
fi
chmod 0644 "$UNIT_DEST"
echo "已生成 unit: $UNIT_DEST"

# ---- env：已有则保留（升级不覆盖配置/口令），仅收紧权限并体检；
# 首次从模板生成，BMUIPASS 留空，新库默认网页向导初始化。
# BMDB 写成本布局实际路径；BMSTATIC 仅 --static 覆盖时写入。先以 0600 建临时文件再 mv，
# 无"先写后 chmod"的可读窗口。----
if [ -f "$ENV_FILE" ]; then
    chmod 0600 "$ENV_FILE"
    echo "保留已有配置: $ENV_FILE（未覆盖）"
else
    ENV_TMP=$ENV_FILE.new.$$
    ( umask 077
      if [ -n "$STATIC" ]; then
        sed -e 's|^BMUIPASS=.*|BMUIPASS=|' \
            -e "s|^# BMDB=.*|BMDB=$DATA_DIR/data.db|" \
            -e "s|^# BMSTATIC=.*|BMSTATIC=$STATIC_DEST|" \
            "$SOURCE/deploy/env.example" > "$ENV_TMP"
      else
        sed -e 's|^BMUIPASS=.*|BMUIPASS=|' \
            -e "s|^# BMDB=.*|BMDB=$DATA_DIR/data.db|" \
            "$SOURCE/deploy/env.example" > "$ENV_TMP"
      fi )
    chmod 0600 "$ENV_TMP"
    mv "$ENV_TMP" "$ENV_FILE"
    echo "已生成配置: $ENV_FILE（0600，BMUIPASS 为空）"
fi
# 不打印口令或设置码。已有数据库的登录密码不受 BMUIPASS 影响。
if awk '/^BMUIPASS=(admin|CHANGE_ME_STRONG_PASSWORD)$/ {found=1} END {exit !found}' "$ENV_FILE"; then
    echo "警告: 新装时不可将 BMUIPASS 设为默认口令或占位值，请编辑 $ENV_FILE" >&2
fi

# ---- 属主：root 且 lvyou 用户已存在才 chown 数据目录；不建用户。----
if [ "$(id -u)" = 0 ]; then
    if id lvyou >/dev/null 2>&1; then
        chown lvyou:lvyou "$DATA_DIR"
        [ "$SYSTEM_LAYOUT" = 1 ] && chown root:root "$ENV_FILE"
    else
        echo "警告: 系统用户 lvyou 不存在，数据目录属主未调整；先执行:" >&2
        echo "  useradd --system --home-dir $DATA_DIR --shell /usr/sbin/nologin lvyou" >&2
        echo "  chown lvyou:lvyou $DATA_DIR" >&2
    fi
fi

echo
echo "安装完成。前缀: $PREFIX  数据: $DATA_DIR  配置: $ENV_FILE"
if [ -n "$BACKUP" ]; then
    echo "回滚旧二进制: cp -p $BACKUP $BIN_DEST && systemctl restart lvyou-smsweb"
fi
echo "下一步（人工执行，本脚本未启用任何服务）:"
echo "  1. 核对 $ENV_FILE（保持 0600）和数据目录。已有登录数据的 Rust 库升级建议设 BMREQUIREDB=1。"
echo "     新装可预设 BMUIPASS 强口令。已有密码在网页中修改。"
echo "     全新空库未预设密码时，默认打开管理台网页向导设置密码；请立即完成首设。"
echo "     仅带码模式需读取 <BMDB>.setup-code（重启换码）；已有待设置库的保护模式默认保留。
     已有管理员不得重新初始化；如升级后仍显示首设，先核对实际运行版本、数据库路径及首设模式。"
if [ "$SYSTEM_LAYOUT" = 1 ]; then
    echo "  2. useradd --system --home-dir /var/lib/lvyou-smsweb --shell /usr/sbin/nologin lvyou  # 已存在则跳过"
    echo "     chown lvyou:lvyou /var/lib/lvyou-smsweb"
    echo "  3. install -m 0644 $UNIT_DEST /etc/systemd/system/lvyou-smsweb.service"
    echo "     systemctl daemon-reload && systemctl enable --now lvyou-smsweb"
    echo "  4. curl -fsS http://127.0.0.1:8000/api/health"
else
    echo "  2. 手动试跑: BMCONFIG=$ENV_FILE $BIN_DEST"
    echo "     然后 curl -fsS http://127.0.0.1:8000/api/health"
    echo "  3. 正式 systemd 部署请用默认前缀重装，或把 $UNIT_DEST"
    echo "     装到 /etc/systemd/system/ 并确保 lvyou 用户对 $DATA_DIR 可写"
fi
