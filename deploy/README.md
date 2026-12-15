# 部署说明（systemd / Docker）— v5.5.0

单进程单二进制 `lvyou-smsweb-rust`（双栈监听 0.0.0.0 + [::]），非 root
运行，密码只进 0600 的 env 文件，永不进 unit/argv/镜像。变量全集见
`env.example`（与 `src/config.rs` 对齐）。

## systemd 安装（生产）

```sh
# 使用随包二进制时跳过前端和后端编译，给 install.sh 指定 --binary
(cd frontend && pnpm install --frozen-lockfile && pnpm run build)
cargo build --release --locked --bin lvyou-smsweb-rust
sudo deploy/install.sh                 # 默认前缀 /opt/lvyou-smsweb
sudoedit /etc/lvyou-smsweb/env         # 设置 BMUIPASS 强口令（保持 0600）
sudo useradd --system --home-dir /var/lib/lvyou-smsweb \
             --shell /usr/sbin/nologin lvyou
sudo chown lvyou:lvyou /var/lib/lvyou-smsweb
sudo install -m 0644 /opt/lvyou-smsweb/systemd/lvyou-smsweb.service \
             /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now lvyou-smsweb
curl -fsS http://127.0.0.1:8000/api/health
```

布局：程序 `/opt/lvyou-smsweb/{bin,share,systemd}`、配置
`/etc/lvyou-smsweb/env`（0600 root:root）、数据 `/var/lib/lvyou-smsweb`
（0700 lvyou，含 data.db）。install.sh 只装文件并打印后续命令，不建
用户、不装包、不启用服务。未设 BMUIPASS、为默认口令 `admin` 或为
已知占位值时后端拒绝启动，unit 的 StartLimit 会让它停在 failed
而非无限重启。
前端用二进制内嵌 UI：unit 不设 `BMSTATIC`（v5.2.1 P1-16，旧 unit
无条件指向不存在的 `share/static` 会让首页变占位页而 health 仍
200）。仅 `install.sh --static DIR` 热替换时才由 env 文件写入
`BMSTATIC` 覆盖；升级后请确认已装 unit 无 `Environment=BMSTATIC=`
行（重跑 install.sh 生成新 unit 并重新 install 到
`/etc/systemd/system/`）。

改密：BMUIPASS 只在首次初始化时生效；之后在 UI 改密
（`POST /api/change-password`），改 env 不改已初始化口令。
改端口等其他变量：改 env 后 `systemctl restart lvyou-smsweb`。

## 升级与回滚

```sh
sudo deploy/install.sh --binary /path/to/new/lvyou-smsweb-rust
sudo systemctl restart lvyou-smsweb
curl -fsS http://127.0.0.1:8000/api/health
```

原地升级保留 env 与 data/ 不动，旧二进制备份为
`bin/lvyou-smsweb-rust.prev.<时间戳>`。回滚：
`cp -p <备份> /opt/lvyou-smsweb/bin/lvyou-smsweb-rust && systemctl restart lvyou-smsweb`
（前提 DB schema 向后兼容；升级前建议另做 DB 备份，见下）。
重复运行 install.sh 幂等：二进制相同跳过替换，env 已存在不覆盖。

备份 DB（在线，WAL 安全）：`sqlite3 /var/lib/lvyou-smsweb/data.db ".backup /path/data-YYYYMMDD.db"`，
备份文件含口令哈希与设备凭据，按 0600 保管。

## 卸载

保留数据（只停服务、删程序，env 与 DB 留待重装接管）：

```sh
sudo systemctl disable --now lvyou-smsweb
sudo rm /etc/systemd/system/lvyou-smsweb.service
sudo systemctl daemon-reload
sudo rm -rf /opt/lvyou-smsweb
# 保留：/etc/lvyou-smsweb/env、/var/lib/lvyou-smsweb/
```

彻底删除（含明文口令 env、DB、备份，一并清掉不留残留）：

```sh
sudo systemctl disable --now lvyou-smsweb
sudo rm /etc/systemd/system/lvyou-smsweb.service
sudo systemctl daemon-reload
sudo rm -rf /opt/lvyou-smsweb /etc/lvyou-smsweb /var/lib/lvyou-smsweb
sudo userdel lvyou
# 另行检查自己放的 DB 备份文件并删除
```

## 从 v5.4 升级

1. 核实原数据库路径 `BMDB` 和原部署配置。停写并备份数据库，保存到独立目录，保留原镜像或原程序及环境文件。SQLite 正在使用 WAL 时，请用上文的在线备份命令或停服后复制完整数据目录。
2. systemd 用户保留旧环境和数据目录，按上文更新程序。若设置了 `BMSTATIC`，请同步更新外部前端或移除覆盖。若以前显式设置过在线判定窗口，检查它与新版本的默认值是否相符。
3. Docker 用户在停掉原容器前运行以下命令，确认挂载类型及数据卷名。过去的 Compose 默认通常是 `deploy_lvyou-data`，项目名不同则前缀不同。旧版直接运行通常是 `lvyou-data`。以实际输出为准。

```sh
docker inspect --format '{{range .Mounts}}{{println .Type .Name .Source .Destination}}{{end}}' lvyou-smsweb
```

4. 如挂载类型是 `volume`，在保留的 `deploy/.env` 中填写 `LVYOU_DATA_VOLUME=原卷名`。用 `docker volume inspect 原卷名` 核实。5.5 将已有卷作为外部卷使用，找不到卷时停止启动。升级不要创建新卷。若为 `bind`，沿用原有的宿主目录挂载，替换 Compose 的服务挂载并移除文件底部的外部卷声明。保留原有的自定义数据库路径。
5. 停止旧服务。使用原 Compose 项目名重建容器。若从直接运行切换到 Compose，可先重命名已停止的同名旧容器以免冲突。下节只执行构建或拉取步骤，跳过新装初始化。不要执行带 `-v` 的清理操作。
6. 检查健康接口返回 `5.5.0`，核对设备、收件箱和配置历史。若出现空库，立即停止服务并检查挂载及数据库路径。回退前另存升级后的数据库，恢复旧镜像、原配置和升级前独立数据库副本。升级后的新增数据不在旧副本中。

## Docker

以下命令在本版源码根目录执行。使用 Linux Docker Compose 2.24 或更高版本。host 网络直接监听宿主端口，默认 8000。两种镜像来源共用 `deploy/.env` 与同一外部卷。

仅全新安装需要初始化文件和数据卷。

```sh
test -e deploy/.env || (umask 077 && cp deploy/env.example deploy/.env)
# 编辑 deploy/.env，填写 BMUIPASS，核实 LVYOU_DATA_VOLUME
docker volume create lvyou-data
```

**本地构建**适用于随包源码，构建时需要能够下载依赖。

```sh
docker compose --env-file deploy/.env -f deploy/docker-compose.yml config --quiet
docker compose --env-file deploy/.env -f deploy/docker-compose.yml up -d --build
```

**预编译镜像**需要先确认 5.5.0 已发布且包含目标平台。默认地址为 `lovexme/lvyou-smsweb:5.5.0`。如用 GHCR，在 `deploy/.env` 设置 `LVYOU_IMAGE=ghcr.io/lovexme/lvyou_smsweb:5.5.0` 并同步替换以下第一条命令中的镜像地址。拉取失败时不要继续运行旧镜像。

```sh
docker buildx imagetools inspect lovexme/lvyou-smsweb:5.5.0
docker compose --env-file deploy/.env -f deploy/docker-compose.yml pull && \
docker compose --env-file deploy/.env -f deploy/docker-compose.yml up -d --no-build
```

启动后执行 `curl -fsS http://127.0.0.1:8000/api/health`。如自行设置了端口，请按实际值替换。外部卷由用户管理，Compose 停止服务时保留数据。

以下为历史版本说明。

## v5.1.1 修复摘要与升级说明

v5.1.1 是针对 v5.1.0 独立复核 10 项已复现问题的修复版（占位清单，
以集成验证报告为准；**真机未验证**，先单机联调、暂缓批量写入）：

1. WiFi 预览绑定设备实例身份：设备被替换/消失后旧预览失效，不会写到另一台。
2. 短信结果不明时原样重试复用原请求号，丢响应不重复发送；明确再发才分配新号。
3. 拨号/挂机区分已受理、执行完成、明确失败、结果未知，不再把受理显示为完成。
4. 转发配置空响应/无成功证据标未确认，不再报成功。
5. 双槽无卡（NOSIM）号码移出发送候选并标不可用，历史号码保留。
6. 设备详情补齐当前 WiFi、信号、固件、运营商（型号与固件、PLMN 与运营商名分开）。
7. 删除已存 WiFi 后回读核对，仍存在提示未确认，不再假报已删除。
8. HTTP 日志读到末尾返回无记录，不再误报网关错误。
9. OTA 仅检查超时不再解释为升级已触发，检查/下发/回读分开显示。
10. 删掉最后一页唯一设备后夹紧页码重取，不再显示 0 台。

另：Docker env 路径统一到 `deploy/.env`（见上）；`/api/health` 的
`version` 改为完整三段版本 `"5.1.1"`（v5.1.0 为原版 `"5.1"`）。

升级（systemd 与 Docker 通用）：

- 旧数据库首次启动自动迁移，无需手工改库；升级前仍建议按上文
  备份 DB，迁移后旧版二进制回滚不保证兼容新 schema。
- 升级前生成的 WiFi/批量配置预览一律失效，升级后重新生成再执行。
- env 不动：systemd 仍 `/etc/lvyou-smsweb/env`；Docker 按上文把
  `.env` 放到 `deploy/.env`。已初始化口令仍以 DB 哈希为准。
- 监控脚本若写死 health `version=="5.1"`，改为 `"5.1.1"`。

## v5.2.0 推送接收部署（可选）

默认禁用。启用：在 env（0600）设 `BMPUSHSECRET=<>=32字符随机串>` 后
重启，设备侧上报地址填 `http://<服务器内网IP>:8000/api/push/device`
并配请求头 `X-Push-Secret`（推荐）或路径 `/api/push/{secret}`。
只许内网，勿做公网端口映射；来源非私网一律拒绝。
与第三方转发二选一：setinf 多 URL 轮询分流不能并行，clean 模板与
标准字段解析互斥，切换前记录原配置。消息开关下发未真机验证，
向导（UI「推送接入」）只生成指引，不自动改设备配置。
可选 `BMHEARTBEATWINDOWSECS`（默认300）、`BMPUSHRETENTIONDAYS`
（默认90，只删超期已读，0=不清理）。轮换密钥=改 env 并同步设备侧。
升级自动迁移 schema v4（v5.2.1：devices AUTOINCREMENT +
identity_unconfirmed），升级前备份 DB；当前 health version 为 "5.5.0"。
v5.2.1 推送 GET 形态亦可接收（FORM query 或 ?p={JSON}，鉴权同
POST），但密钥与正文进 URL 日志，能用 POST+请求头就不要用 GET；
旧预览升级后失效需重新生成；普通转发/SIM 批量/批量删除 API
直调须带 confirm:true，增强转发须先预览。

## 安全要点

- 运行用户：systemd 专用系统用户 `lvyou` / Docker uid 1000，均非 root；
  unit 沙箱逐项理由写在 `lvyou-smsweb.service` 注释（扫描只做 TCP
  探测 + exec `ip` 猜网段 + 读 /proc/net/arp，无 raw socket/ICMP，
  能力全清、AF_NETLINK 保留）。
- 密码：env 0600；模板与 install.sh 生成的 env 中 BMUIPASS 均
  留空，人工填强口令后才可启动；空/admin/已知占位值后端拒绝
  启动（P1-17，BMPUSHSECRET/BMMETRICS_TOKEN 占位同理）。env 值
  字面解析，特殊字符不会被 shell 执行；不要 `source` 这个文件。
- 前端：rust-embed 内嵌单二进制，install/Docker 不再随包 static，
  unit/镜像不设 BMSTATIC（P1-16）；BMSTATIC 仅经 env 文件作
  外部目录覆盖（install.sh --static 热替换 UI/调试）。

## 验证状态（2026-12-14，阶段3 D路）

已实测：install.sh 临时前缀安装/启动 health/升级保留/幂等、
systemd-analyze verify（临时路径副本）。细节见阶段3 D路报告。
未实测：Docker 构建与 compose（含 v5.1.1 的 `config --quiet` 核验，
本机无 docker，未实跑）、真机 systemd 下
沙箱内扫描（PrivateDevices/ProtectProc/SystemCallFilter 等为代码
推理安全，目标机须跑一次扫描 + `systemd-analyze security` 复核）、
release 二进制（冒烟用 target/debug 构建）。
