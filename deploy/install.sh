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
# Validate the native Linux ELF header and its program-header table without
# executing the supplied file. This is not proof of package provenance.
case $(uname -m) in
    x86_64|amd64) ELF_CLASS=2; ELF_ENDIAN=1; ELF_MACHINE=62 ;;
    aarch64|arm64) ELF_CLASS=2; ELF_ENDIAN=1; ELF_MACHINE=183 ;;
    i386|i486|i586|i686) ELF_CLASS=1; ELF_ENDIAN=1; ELF_MACHINE=3 ;;
    armv6l|armv7l|armv8l) ELF_CLASS=1; ELF_ENDIAN=1; ELF_MACHINE=40 ;;
    riscv64) ELF_CLASS=2; ELF_ENDIAN=1; ELF_MACHINE=243 ;;
    ppc64le) ELF_CLASS=2; ELF_ENDIAN=1; ELF_MACHINE=21 ;;
    ppc64) ELF_CLASS=2; ELF_ENDIAN=2; ELF_MACHINE=21 ;;
    s390x) ELF_CLASS=2; ELF_ENDIAN=2; ELF_MACHINE=22 ;;
    *) echo "错误: 无法验证当前主机架构的 ELF，请使用该平台支持的安装方式。" >&2; exit 1 ;;
esac
validate_elf() (
    candidate=$1
    bytes=$(wc -c < "$candidate") || exit 1
    header=$(LC_ALL=C od -An -v -t u1 -N 64 "$candidate") || exit 1
    printf '%s\n' "$header" | LC_ALL=C awk -v size="$bytes" \
        -v cls="$ELF_CLASS" -v endian="$ELF_ENDIAN" -v machine="$ELF_MACHINE" '
        { for (i=1;i<=NF;i++) h[n++]=$i }
        function u(pos, width,   x,j) {
            if (endian==1) for (j=width-1;j>=0;j--) x=x*256+h[pos+j]
            else for (j=0;j<width;j++) x=x*256+h[pos+j]
            return x
        }
        END {
            eh=cls==2?64:52; ph=cls==2?56:32; w=cls==2?8:4
            if (n<eh || h[0]!=127 || h[1]!=69 || h[2]!=76 || h[3]!=70 ||
                h[4]!=cls || h[5]!=endian || h[6]!=1 || (h[7]!=0 && h[7]!=3) ||
                (u(16,2)!=2 && u(16,2)!=3) || u(18,2)!=machine || u(20,4)!=1 ||
                u(24,w)==0 || u(eh-12,2)!=eh || u(eh-10,2)!=ph) exit 1
            off=u(24+w,w); num=u(eh-8,2)
            if (off<eh || num<1 || num==65535 || off+num*ph>size) exit 1
        }'
)
if ! validate_elf "$BINARY"; then
    echo "错误: 文件不是适用于当前主机架构的完整 Linux ELF 可执行文件: $BINARY" >&2
    exit 1
fi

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

# Lock all installation changes to this prefix. Never auto-remove another
# installer's lock (including after an interrupted/killed process).
mkdir -p -- "$PREFIX"
LOCK_DIR=$PREFIX/.install.lock
if ! mkdir -- "$LOCK_DIR"; then
    echo "错误: 安装锁存在或无法创建: $LOCK_DIR。确认没有安装进程后才能手工清理残留锁。" >&2
    exit 1
fi
BIN_TMP=
ENV_TMP=
BACKUP_PENDING=
STATIC_TMP=
STATIC_PREV=
STATIC_INSTALLED=0
INSTALL_COMMITTED=0
cleanup_install() {
    rc=$?
    trap - EXIT
    # A signal after the final atomic binary rename (but before the shell
    # records success) must not tear down the now-published configuration.
    if [ -n "$BIN_TMP" ] && [ ! -e "$BIN_TMP" ] && [ -f "$BIN_DEST" ]; then
        INSTALL_COMMITTED=1
    fi
    if [ "$rc" != 0 ] && [ "$INSTALL_COMMITTED" = 0 ]; then
        # Remove only this run's newly published configuration, never an
        # existing or independently replaced env file.
        if [ -n "$ENV_TMP" ] && [ "$ENV_TMP" -ef "$ENV_FILE" ]; then
            rm -f -- "$ENV_FILE" || :
        fi
        if [ "$STATIC_INSTALLED" = 1 ] && [ ! -e "$STATIC_TMP" ] && [ -d "$STATIC_DEST" ]; then
            # This is the installer-created tree, not the user's old static files.
            rm -rf -- "$STATIC_DEST" || :
        fi
        if [ -n "$STATIC_PREV" ] && [ -d "$STATIC_PREV" ] && [ ! -e "$STATIC_DEST" ]; then
            mv -- "$STATIC_PREV" "$STATIC_DEST" ||
                echo "警告: 静态文件恢复失败，原目录仍保留在 $STATIC_PREV" >&2
        fi
    fi
    [ -z "$BIN_TMP" ] || rm -f -- "$BIN_TMP" || :
    [ -z "$STATIC_TMP" ] || rm -rf -- "$STATIC_TMP" || :
    [ -z "$ENV_TMP" ] || rm -f -- "$ENV_TMP" || :
    [ -z "$BACKUP_PENDING" ] || rm -f -- "$BACKUP_PENDING" || :
    rmdir -- "$LOCK_DIR" || :
    exit "$rc"
}
trap cleanup_install EXIT
trap 'exit 1' HUP INT TERM

[ ! -L "$BIN_DEST" ] && { [ ! -e "$BIN_DEST" ] || [ -f "$BIN_DEST" ]; } ||
    { echo "错误: 已安装程序路径不是普通文件: $BIN_DEST" >&2; exit 1; }
[ ! -L "$ENV_FILE" ] && { [ ! -e "$ENV_FILE" ] || [ -f "$ENV_FILE" ]; } ||
    { echo "错误: 配置路径不是普通文件: $ENV_FILE" >&2; exit 1; }

data_new=0
[ -d "$DATA_DIR" ] || data_new=1
env_dir=$(dirname -- "$ENV_FILE")
env_dir_new=0
[ -d "$env_dir" ] || env_dir_new=1
mkdir -p "$PREFIX/bin" "$PREFIX/share/docs" "$PREFIX/systemd" "$env_dir" "$DATA_DIR"
[ "$data_new" = 0 ] || chmod 0700 "$DATA_DIR"
if [ "$env_dir_new" = 1 ]; then
    if [ "$SYSTEM_LAYOUT" = 1 ]; then chmod 0755 "$env_dir"; else chmod 0700 "$env_dir"; fi
fi

# Stage it on the destination filesystem, then validate the actual copied
# bytes. Nothing has replaced the installed binary if this step fails.
BACKUP=
if [ -f "$BIN_DEST" ] && cmp -s "$BINARY" "$BIN_DEST"; then
    echo "二进制与已装版本相同，跳过替换"
else
    BIN_TMP=$(mktemp "$BIN_DEST.new.XXXXXX")
    cp -- "$BINARY" "$BIN_TMP"
    chmod 0755 "$BIN_TMP"
    validate_elf "$BIN_TMP" || { echo "错误: 暂存二进制文件校验失败，未替换已安装程序" >&2; exit 1; }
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

# ---- 前端静态：先复制整套到同一文件系统，最后更换。 ----
if [ -n "$STATIC" ]; then
    [ ! -L "$STATIC_DEST" ] && { [ ! -e "$STATIC_DEST" ] || [ -d "$STATIC_DEST" ]; } ||
        { echo "错误: 静态目录路径不是普通目录: $STATIC_DEST" >&2; exit 1; }
    STATIC_TMP=$(mktemp -d "$STATIC_DEST.new.XXXXXX")
    cp -R -- "$STATIC/." "$STATIC_TMP/"
    chmod 0755 "$STATIC_TMP"
else
    echo "未安装新的外部前端（未给 --static）；实际使用的前端取决于现有 BMSTATIC。"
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

# ---- env：已有则原样保留（不覆盖配置、口令或改变现有权限）；
# 首次从模板生成，BMUIPASS 留空，新库默认网页向导初始化。
# BMDB 写成本布局实际路径；BMSTATIC 仅 --static 覆盖时写入。先以 0600 建临时文件再 mv，
# 无"先写后 chmod"的可读窗口。----
env_existing=0
env_for_inspection=$ENV_FILE
if [ -f "$ENV_FILE" ]; then
    env_existing=1
    echo "保留已有配置: $ENV_FILE（未覆盖）"
    permissions=$(stat -c '%a' -- "$ENV_FILE" 2>/dev/null || :)
    case $permissions in
        *[1-7][0-7]|*[0-7][1-7]|'')
            echo "警告: 配置权限过宽或无法核实。请确认服务能够读取后手工收紧至 0600: $ENV_FILE" >&2 ;;
    esac
else
    ENV_TMP=$(mktemp "$ENV_FILE.new.XXXXXX")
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
    env_for_inspection=$ENV_TMP
fi
# 不打印口令或设置码。已有数据库的登录密码不受 BMUIPASS 影响。
if awk '/^BMUIPASS=(admin|CHANGE_ME_STRONG_PASSWORD)$/ {found=1} END {exit !found}' "$env_for_inspection"; then
    echo "警告: 新装时不可将 BMUIPASS 设为默认口令或占位值，请编辑 $ENV_FILE" >&2
fi

# Summarize only known policy names; never source the env file or print
# its values. The database marker and systemd overrides determine actual mode.
mode=$(LC_ALL=C awk '
    /^[[:space:]]*BMSETUPMODE[[:space:]]*=/ {
        v=$0; sub(/^[^=]*=/,"",v); gsub(/^[[:space:]]+|[[:space:]]+$/,"",v)
        if (v ~ /^".*"$/ || v ~ /^\047.*\047$/) v=substr(v,2,length(v)-2)
        gsub(/^[[:space:]]+|[[:space:]]+$/,"",v); v=tolower(v)
    }
    END {
        if (v=="") print "默认（全新空库打开网页向导；旧待设置库沿用数据库保护）"
        else if (v=="open" || v=="lan" || v=="code") print v
        else print "无法识别（请核对配置；不显示原始值）"
    }' "$env_for_inspection")
echo "配置文件的 BMSETUPMODE: $mode"
echo "实际首设模式以运行中 /api/setup/status 的 mode 为准；已初始化库不会重新设置。"
if [ "$env_existing" = 1 ]; then
    echo "已有配置含自定义路径或 systemd 覆盖时，请核对实际 BMDB、BMSTATIC、端口与原有服务；建议将配置权限限制为 0600。"
    if [ -n "$STATIC" ]; then
        echo "已保留原设置；若要切换至此次安装的外部前端，请手工核对并设置 BMSTATIC=$STATIC_DEST。"
    fi
fi

# Never chmod/chown existing database files or an existing data directory.
if [ "$(id -u)" = 0 ] && [ "$data_new" = 1 ]; then
    if id lvyou >/dev/null 2>&1; then
        chown lvyou:lvyou "$DATA_DIR"
    else
        echo "警告: 系统用户 lvyou 不存在；启动前请创建用户并赋予该数据目录的必要权限。" >&2
    fi
fi

# Keep a uniquely named previous static tree. If publishing the new tree or
# installing the binary fails, the trap restores the old static path.
if [ -n "$STATIC_TMP" ]; then
    if [ -d "$STATIC_DEST" ]; then
        STATIC_PREV=$(mktemp -d "$STATIC_DEST.prev.XXXXXX")
        rmdir -- "$STATIC_PREV"
        mv -- "$STATIC_DEST" "$STATIC_PREV"
    fi
    STATIC_INSTALLED=1
    mv -- "$STATIC_TMP" "$STATIC_DEST"
    STATIC_TMP=
    echo "已装前端静态: $STATIC_DEST"
    [ -z "$STATIC_PREV" ] || echo "原外部前端已备份: $STATIC_PREV"
fi

# Publish the staged 0600 config without replacing anybody else's file. Keep
# its temporary hardlink until completion to identify our own file on failure.
if [ -n "$ENV_TMP" ]; then
    ln -T -- "$ENV_TMP" "$ENV_FILE"
    echo "已生成配置: $ENV_FILE（0600，BMUIPASS 为空）"
fi

# Keep each old executable, even for repeated upgrades within the same second.
if [ -n "$BIN_TMP" ]; then
    if [ -f "$BIN_DEST" ]; then
        BACKUP_PENDING=$(mktemp "$BIN_DEST.prev.$(date +%Y%m%d%H%M%S).XXXXXX")
        cp -p -- "$BIN_DEST" "$BACKUP_PENDING"
        BACKUP=$BACKUP_PENDING
        BACKUP_PENDING=
        echo "旧二进制已备份: $BACKUP"
    fi
    mv -- "$BIN_TMP" "$BIN_DEST"
    INSTALL_COMMITTED=1
    BIN_TMP=
    echo "已装二进制: $BIN_DEST"
fi
# Do not undo a complete installation if only subsequent output fails.
INSTALL_COMMITTED=1

echo
echo "安装完成。前缀: $PREFIX  数据: $DATA_DIR  配置: $ENV_FILE"
if [ -n "$BACKUP" ]; then
    echo "回滚（人工）：先停止正在运行的服务；保留升级后数据库和配置的独立备份。"
    echo "若数据库已迁移，请恢复与旧程序匹配的升级前数据库完整备份、原配置和 unit，勿混用 SQLite WAL/SHM。"
    echo "恢复旧二进制 $BACKUP 至 $BIN_DEST 后，若修改过 unit 请 daemon-reload，再启动并验证。"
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
    echo "  3. 全新安装可安装示例 unit: install -m 0644 $UNIT_DEST /etc/systemd/system/lvyou-smsweb.service"
    echo "     全新安装: systemctl daemon-reload && systemctl enable --now lvyou-smsweb"
    echo "     升级: 先备份原数据库、配置及已安装 unit，停止服务；核对新 unit 与自定义项后合并所需变更，不要直接覆盖。"
    echo "     如更改了 unit，执行 systemctl daemon-reload；再 systemctl start lvyou-smsweb，保留原启用策略。"
    echo "  4. 验证健康及首设状态（默认端口示例，若已修改请替换端口）:"
    echo "     curl -fsS http://127.0.0.1:8000/api/health && curl -fsS http://127.0.0.1:8000/api/setup/status"
else
    echo "  2. 手动试跑: BMCONFIG=$ENV_FILE $BIN_DEST"
    echo "     然后 curl -fsS http://127.0.0.1:8000/api/health"
    echo "  3. 正式 systemd 部署请用默认前缀重装，或把 $UNIT_DEST"
    echo "     装到 /etc/systemd/system/ 并确保 lvyou 用户对 $DATA_DIR 可写"
fi
