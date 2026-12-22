#!/bin/sh
# 只读诊断。只调用 docker inspect 和 docker logs，不访问板子、不打印原始日志或环境值。
set -eu
name=${1:-lvyou-smsweb}
case "$name" in
  -*|*[!a-zA-Z0-9_.-]*) echo "请指定容器名或 ID" >&2; exit 2;;
esac
command -v docker >/dev/null 2>&1 || { echo "未找到 docker 命令。请在 NAS 主机运行。" >&2; exit 1; }
info=$(docker inspect --type container --format '{{.Id}} {{.HostConfig.NetworkMode}} {{.RestartCount}}' "$name") || {
  echo "无法读取容器，请核实容器名和 Docker 访问权限。" >&2; exit 1;
}
id=${info%% *}
rest=${info#* }
net=${rest% *}
restarts=${rest##* }
printf '检查时间 %s\n' "$(date '+%Y-%m-%d %H:%M:%S %z')"
docker inspect --type container --format '容器 {{.Name}}  ID {{printf "%.12s" .Id}}
镜像 {{.Config.Image}}  镜像 ID {{.Image}}
创建于 {{.Created}}  最近启动 {{.State.StartedAt}}
状态 {{.State.Status}}  退出码 {{.State.ExitCode}}  OOMKilled={{.State.OOMKilled}}  健康={{if .State.Health}}{{.State.Health.Status}}{{else}}未配置{{end}}
网络 {{.HostConfig.NetworkMode}}  运行用户 {{if .Config.User}}{{.Config.User}}{{else}}未指定{{end}}
重启策略 {{.HostConfig.RestartPolicy.Name}}  最大重试配置 {{.HostConfig.RestartPolicy.MaximumRetryCount}}  本容器重启计数 {{.RestartCount}}
{{range .Mounts}}挂载类型 {{.Type}}  容器内目标 {{.Destination}}  可写={{.RW}}
{{else}}没有挂载，请在更新前确认数据备份。
{{end}}' "$id"
case "$net" in
  host) echo "使用 Host。直接检查 SERVER_PORT、端口占用和所选设备网段。" ;;
  none) echo "容器网络已关闭，无法和局域网板子通信。" ;;
  *) echo "当前未使用 Host。请核对实际网络驱动、端口映射和板子所在的私有网段。" ;;
esac
if [ "$restarts" -gt 0 ]; then
  echo "当前容器曾重启。请间隔一分钟再看同一 ID 的计数是否增加。"
else
  echo "当前计数为 0。更新重建会换 ID，不能排除更早的故障。"
fi
echo "最近 200 行日志的关键词分类，仅供定位，未输出日志原文。"
# 管道只输出固定文字。即使日志里含登录密码、令牌或短信也不回显。
( docker logs --tail 200 "$id" 2>&1 || printf '\n__LVYOU_LOG_READ_FAILED__\n' ) |
awk '
/^__LVYOU_LOG_READ_FAILED__$/ {readerr=1}
/BMCONFIG|BMREQUIREDB|升级前检查失败|升级保护|无法识别绿邮数据表|保护备份/ {upgrade=1}
/BMUIPASS|初始口令|默认口令/ {p=1}
/首次启动.*(首次设置|向导)|一次性设置码|BMSETUPMODE/ {setup=1}
/无法写入设置码文件|清理设置码文件失败/ {db=1}
/address already in use|Address already in use|占用|SERVER_PORT|端口.*整数/ {port=1}
/unable to open database file|readonly database|Permission denied|数据库目录|仅可读|无法读写|目录权限|Read-only file system|无法收紧数据库文件|数据库文件必须是普通文件|数据库及其辅助文件必须是普通文件/ {db=1}
/database is locked|database table is locked|SQLITE_BUSY/ {locked=1}
/No space left on device|database or disk is full/ {full=1}
/no such column|duplicate column name|no such table|migration failed/ {schema=1}
/exec format error|cannot execute binary file/ {arch=1}
/IPv6.*(失败|不可用)|address family not supported|Address family not supported/ {v6=1}
/配置错误|启动失败|Application startup failed|Error loading ASGI/ {start=1}
END {
 if (readerr) {print "未能获取日志，请在面板查看。"; exit}
 if(upgrade) print "• 配置或升级保护，核对 BMCONFIG/项目变量、旧数据卷、数据库文件和升级备份"
 if(p) print "• 面板初始化密码或配置提示"
 if(setup) print "• 日志中有首次设置提示。新装默认直接网页向导（含域名/反代）；启用 BMSETUPMODE=code 才需从数据卷取码。升级出现首设时请先停服核对原卷。"
 if(port) print "• 端口配置或占用"
 if(db) print "• 数据库路径、只读挂载或权限"
 if(locked) print "• 数据库被占用，检查并行运行的旧实例"
 if(full) print "• 存储空间不足"
 if(schema) print "• 旧数据库结构或迁移问题"
 if(arch) print "• 镜像架构或启动命令"
 if(v6) print "• IPv6 监听提示，检查 IPv4 是否仍在运行"
 if(start) print "• 进程配置或启动失败"
 if(!upgrade&&!p&&!setup&&!port&&!db&&!locked&&!full&&!schema&&!arch&&!v6&&!start) print "未命中常见关键词，请结合面板事件和实际重启时间判断。"
}'
