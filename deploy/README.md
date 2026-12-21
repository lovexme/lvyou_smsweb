# 绿邮管理台部署指南 · v5.5.10

[面板安装](#面板安装) · [升级与回退](#升级与回退) · [故障排查](#故障排查) · [Docker 构建与外部卷部署](#docker) · [systemd](#systemd-安装生产)

## 安装前确认

| 设置 | 取值 |
|---|---|
| Web 端口 `SERVER_PORT` | 默认 `8000`。可选 1–65535，非 root 容器建议用未占用的高位端口，例如 `18080` |
| 登录账号 `BMUIUSER` | 默认 `admin`，每次启动读取 |
| 登录密码 `BMUIPASS` | 自行生成随机强密码，拒绝空值、`admin` 和已知占位值。两份 Compose 文件每次解析都要求填写，程序仅在首次初始化时采用。已有库在 UI「设置」里改密 |
| 在线判定窗口 `BMHEARTBEATWINDOWSECS` | 默认 2700 秒，须为正整数；设备最后一次活动超过窗口后显示离线 |
| 后台探活间隔 `BMPROBEINTERVALSECS` | 默认 2400 秒，可设为 0 关闭；启用时应小于在线判定窗口，留出处理余量 |
| 默认设备范围 `BMSCANCIDR` | 单个私有 IPv4 或私网网段（/22 至 /32）。留空时参考可用网卡。该值只设置默认范围，不会启动扫描 |
| 防止旧库丢失 `BMREQUIREDB` | 默认 `0`。仅已有 Rust 面板登录数据的用户可设为 `1`，数据库缺失、空库或缺少初始化记录时拒绝启动 |
| 数据卷 | 容器内挂载目录为 `/var/lib/lvyou-smsweb`，默认库为其中的 `data.db`。挂载整个目录以保留 SQLite 辅助文件和快照 |

仅在可信内网部署。程序监听所有 IPv4 接口，有条件时同时监听 IPv6。Linux Host 网络直接使用宿主端口，端口映射不生效。环境变量变更后需保留原卷、重建容器。单击“重启”不会应用新配置。

配置模板见 [env.example](env.example)。配置文件权限设为 0600，不提交，不用 `source` 执行。Compose 的 `.env` 对未加引号和双引号的值会做变量插值，含 `$` 的值可用单引号。面板的普通环境变量输入框直接填原值。程序读取 `BMCONFIG` 时剥离一层成对的单引号或双引号，不做变量插值。`docker run --env-file` 会保留引号，不要照搬 Compose 引号。跨方式部署可选长随机字母数字密码。

## 面板安装

适合在 Linux NAS、1Panel 等平台**全新安装**，支持哪些架构以镜像清单为准。发布目标为 Linux AMD64 和 ARM64。只选下面一种方式。升级请跳过新建卷，先看[升级与回退](#升级与回退)。

1. **直接拉取镜像**。填写 `lovexme/lvyou-smsweb:5.5.10` 或 `ghcr.io/lovexme/lvyou_smsweb:5.5.10`，选择 Host，填写首次密码，按需设置上表其他环境变量。创建独立持久卷并挂到上表目录。若用宿主机文件夹，确保容器 UID/GID 1000:1000 对该目录有读写和进入权限。保留默认入口与运行用户，初次关闭自动重启。
2. **纯镜像编排**。将 [compose.panel.yml](compose.panel.yml) 粘贴至面板编排页面。先在项目环境变量中设置 `BMUIPASS`，其他值按需修改；模板已将 `BMHEARTBEATWINDOWSECS` 与 `BMPROBEINTERVALSECS` 从面板项目变量传入容器。这份文件不依赖源码或 `env_file`，默认自动创建或复用 `lvyou-panel-data`。新装前确认该卷名未被其他实例占用。附加应用变量需在服务的 `environment` 中显式声明。面板若不支持项目变量插值，请改用直接拉取方式。

安装完成后，用浏览器访问 `http://<服务器内网IP>:18080/api/health`（使用默认端口时换成 `8000`）。确认 `version` 为 `5.5.10`、`db` 为 `ok`，再去首页登录。重建并保留卷后，复核原数据仍在。

两份 Compose 模板默认 `on-failure:3`，异常退出最多重试三次，Docker 服务重启后不会自动拉起。确认运行正常且需要开机启动时，设置 `LVYOU_RESTART=unless-stopped`，重建容器。面板直接创建的容器则修改面板的重启策略。

若只是排查设备间歇显示离线，可在一套测试部署中试用 `BMPROBEINTERVALSECS=600`（10 分钟），保持 `BMHEARTBEATWINDOWSECS=2700`（45 分钟），重建后观察；项目默认仍为 2400 / 2700 秒。短间隔会增加设备请求量，不宜不加区分地用在所有实例上。

### 在网页调整探活间隔

登录后打开「系统设置 → 在线探活」。可以选择常用间隔、自定义整分钟数、关闭，或恢复「跟随部署配置」。网页保存后的设置存入 SQLite 数据卷，优先于部署变量，不必重启；跟随部署时仍以 `BMPROBEINTERVALSECS` 为准。网页自定义至少 5 分钟，且必须短于 `BMHEARTBEATWINDOWSECS`。如果后来缩短了部署窗口，原设置不再有效时先回退到部署间隔，设置页会提示原因。

连接失败或超时时，先等待 2 秒重试一次。仍失败且最近在线的设备在常规轮结束后再复查一次，默认等待 60 秒，短窗口按剩余时间缩短。调整设置或下一轮到期会取消剩余复查。认证失败不会反复重试。上轮统计保存在数据库，手动刷新统计不会访问设备。若整轮耗时超过在线窗口余量，仍可能短暂显示离线。

默认仍是每 40 分钟探活、45 分钟判离线。设置页按当前设备数估算未含重试的每小时请求量；单轮最多 16 台并发，不叠跑下一轮。整轮过慢时会延后下轮，不追补挤压设备。设备较多时先留原间隔；若需要试 20 分钟等更短的间隔，先对照一轮耗时和容器日志。

## 镜像发布与核验

推送到 main 且 Cargo 版本升高时，两条流水线各自在完成双平台检查后核对同一提交的 Git 版本标签。已存在的正式镜像标签会跳过发布。构建记录提供每个仓库的镜像摘要，生产环境可用 `镜像名@sha256:摘要` 固定制品。请在更新前确认仓库已有所需版本和平台。手动构建不会替换正式版本号，浮动标签仅在提交仍为 main 最新提交时更新。

## 在 NAS 上选择扫描网段

Linux 新装推荐 [Host 模板](compose.panel.yml)。Host 使用宿主机端口，不要再发布同一端口。单独拉取镜像时请在面板选择网络模式，环境变量 `BMNETWORKMODE` 只供显示。升级时保留原网络和端口即可。

如果继续使用 [Bridge 模板](compose.bridge.yml)，用 `LVYOU_HOST_PORT` 指定访问端口，默认 18080 映射到容器内 8000。单独创建容器时手工发布 `18080:8000` 并设置 `SERVER_PORT=8000`。如需设备回传，请填写板子能访问的 NAS 内网地址和宿主机映射端口，检查防火墙和网段是否冲突。

1. 打开「设置 → 关于 → 刷新诊断」。网卡推测可能受虚拟网桥、VLAN 和宿主机设置影响。挂载检测无法确认卷名或更新后是否复用。面板不会读取 Docker socket。
2. 在设备页点「扫描」。先填已知在线的单台板子 IPv4。设备端口默认 80，连接超时默认 600 毫秒，可在高级设置中调整。单台 IP 可填自定义设备账号和密码。通过验证后凭据随设备保存到服务器，浏览器只在当前标签页记住已提交的范围。
3. 选择板子所在私网。例如地址为 `192.168.31.25`、掩码为 `255.255.255.0` 时可填 `192.168.31.0/24`。多网卡或 Bridge 可用 `BMSCANCIDR` 指定默认值。设备或页面地址推算的 /24 需自行核对，公网域名和 IPv6 不能推算家庭网段。
4. 自动选择会跳过常见容器虚拟网卡。多网段、无可用地址或无法确认容器网络时需要手动选择。程序不会遍历全部私网，也不会自动修改容器网络。可在上次扫描结果中区分连接失败、超时、设备不匹配和认证失败。未找到设备的地址数不等于离线设备数。

## 升级与回退

5.5.10 在迁移原有数据库前，将经过校验的 SQLite 副本写到 `<BMDB>.backups/upgrade-5.5.10-*.sqlite`。副本包含已提交的 WAL 数据。请给卷留出至少一份数据库副本和临时空间。该副本与定时备份分开保留，迁出并校验后由管理员决定何时清理。同一版本正常重启不会重复复制。备份失败时检查目录写权限、可用空间和日志，勿删除原库或跳过校验。

已在使用 Rust 面板并设置过登录密码的用户，建议升级时加入 `BMREQUIREDB=1`，尤其是飞牛面板直接点击更新的部署。这个开关会拒绝缺失或未初始化的库，但无法辨别另一套已初始化的库。仍须核对原卷。旧设备库第一次迁移需要新建登录设置时，先做独立备份并保持此开关关闭，提供新的强口令。

1. 核实原数据库路径 `BMDB` 和原部署配置。停写并备份数据库，保存到独立目录，保留原镜像或原程序及环境文件。SQLite 正在使用 WAL 时，请用[在线备份说明](../docs/upgrade-5.5.md#升级前)或停服后复制完整数据目录。
2. systemd 用户保留旧环境和数据目录，按下文更新程序。若设置了 `BMSTATIC`，请同步更新外部前端或移除覆盖。若以前显式设置过在线判定窗口，检查它与新版本的默认值是否相符。
3. Docker 用户在停掉原容器前运行以下命令，确认挂载类型及数据卷名。过去的 Compose 默认通常是 `deploy_lvyou-data`，项目名不同则前缀不同。旧版直接运行通常是 `lvyou-data`。以实际输出为准。

```sh
docker inspect --format '{{range .Mounts}}{{println .Type .Name .Source .Destination}}{{end}}' lvyou-smsweb
```

4. 使用源码版 Compose 时，如挂载类型是 `volume`，在保留的 `deploy/.env` 中填写 `LVYOU_DATA_VOLUME=原卷名`。用 `docker volume inspect 原卷名` 核实。5.5 将已有卷作为外部卷使用，找不到卷时停止启动。升级不要创建新卷。若为 `bind`，沿用原有的宿主目录挂载，替换 Compose 的服务挂载并移除文件底部的外部卷声明。保留原有的自定义数据库路径。
5. 停止旧服务。使用原 Compose 项目名重建容器。若从直接运行切换到 Compose，可先重命名已停止的同名旧容器以免冲突。按下文 Docker 章节只执行构建或拉取和启动步骤，跳过新装初始化。不要执行带 `-v` 的清理操作。
6. 检查健康接口返回 `5.5.10`，刷新网页后再操作设备。旧版删除请求缺少设备实例标识时会被拒绝。核对设备、收件箱和配置历史，详见[升级注意事项](../docs/upgrade-5.5.md)。若出现空库，立即停止服务并检查挂载及数据库路径。回退前另存升级后的数据库，恢复旧镜像、原配置和升级前独立数据库副本。升级后的新增数据不在旧副本中。

面板原地更新时沿用原部署的卷名、路径和环境。若从外部卷切换到面板模板，务必先核实卷名，取消底部 `external: true` 的注释并设置 `LVYOU_DATA_VOLUME` 为原卷名，防止拼错名称时自动创建空卷。一次只运行一个写入该库的实例。

## 故障排查

可在 NAS 主机运行 `sh deploy/nas-check.sh lvyou-smsweb`。脚本只读容器信息和最近 200 行日志，显示分类结果。分享前请检查镜像名、容器名和挂载目标。间隔一分钟对比容器 ID 和重启计数。ID 不变而计数增长时查首次错误和 OOMKilled。反复换 ID 时核对面板和自动更新任务。更新时只重建一次通常正常，旧容器的计数不会带到新 ID。

先看面板日志或运行 `docker logs --tail 80 lvyou-smsweb`，按实际容器名替换。区分部署前报错、进程退出和健康检查失败。

| 现象 | 先检查 |
|---|---|
| 找不到镜像或没有匹配架构 | 确认版本与平台已发布。不要继续使用旧缓存，可改为本地构建 |
| Compose 报缺少变量或外部卷 | 面板要填项目变量，源码版要核实 `deploy/.env` 和已有卷。此时容器可能尚未创建 |
| 容器退出或反复重启 | 暂停面板自动重启，核实首次密码、端口占用和数据路径，修正配置后重建 |
| 无法打开数据库 | 检查挂载目标、目录权限、剩余空间及卷是否只读。不要通过删除原库解决 |
| 容器运行但不健康 | 检查实际端口与 `/api/health` 返回。健康状态本身不会让普通 Docker Engine 自动重启容器 |
| 能打开页面但无法登录 | 确认用户名和原数据卷，旧库仍使用此前密码。检查 Compose 变量插值是否改变了首次密码 |
| 管理台可访问但没有设备 | 健康检查只确认管理服务和数据库。先确认 Host 模式，以及宿主机是否能连到设备所在的内网。多网卡时确认选的是设备网段；跨 VLAN 时需已有路由和放行规则，Host 网络不会绕过隔离 |
| 设备能找到但会间歇显示离线 | 核对后台探活是否关闭、探活间隔是否小于在线窗口；更改面板变量后保留原卷并重建容器 |

## Docker

以下命令在本版源码根目录执行。使用 Linux 和 Docker Compose v2。host 网络直接监听宿主端口，默认 8000。两种镜像来源共用 `deploy/.env` 与同一外部卷。

仅全新安装需要初始化文件和数据卷。

```sh
test -e deploy/.env || (umask 077 && cp deploy/env.example deploy/.env)
# 编辑 deploy/.env，填写 BMUIPASS，核实 LVYOU_DATA_VOLUME
docker volume create lvyou-data  # 如已改 LVYOU_DATA_VOLUME，用对应新卷名
```

**本地构建**适用于随包源码，构建时需要能够下载依赖。

```sh
docker compose --env-file deploy/.env -f deploy/docker-compose.yml config --quiet
docker compose --env-file deploy/.env -f deploy/docker-compose.yml up -d --build
```

**预编译镜像**需要先确认 5.5.10 已发布且包含目标平台。默认地址为 `lovexme/lvyou-smsweb:5.5.10`。如用 GHCR，在 `deploy/.env` 设置 `LVYOU_IMAGE=ghcr.io/lovexme/lvyou_smsweb:5.5.10` 并同步替换以下第一条命令中的镜像地址。拉取失败时不要继续运行旧镜像。

```sh
docker buildx imagetools inspect lovexme/lvyou-smsweb:5.5.10
docker compose --env-file deploy/.env -f deploy/docker-compose.yml pull && \
docker compose --env-file deploy/.env -f deploy/docker-compose.yml up -d --no-build
```

启动后执行 `curl -fsS http://127.0.0.1:8000/api/health`。如自行设置了端口，请按实际值替换。外部卷由用户管理，Compose 停止服务时保留数据。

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

## systemd 升级与回滚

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

## 推送接收部署（可选）

默认禁用。启用：在 env（0600）设置至少 32 字符的随机 `BMPUSHSECRET` 后
重建容器或重启 systemd 服务，设备侧上报地址填 `http://<服务器内网IP>:8000/api/push/device`
并配请求头 `X-Push-Secret`（推荐）或路径 `/api/push/{secret}`。
只许内网，勿做公网端口映射；来源非私网一律拒绝。
与第三方转发二选一：setinf 多 URL 轮询分流不能并行，clean 模板与
标准字段解析互斥，切换前记录原配置。消息开关下发未真机验证，
向导（UI「推送接入」）只生成指引，不自动改设备配置。
可选 `BMHEARTBEATWINDOWSECS`（默认 2700）、`BMPROBEINTERVALSECS`（默认 2400，0 关闭）、`BMPUSHRETENTIONDAYS`
（默认90，只删超期已读，0=不清理）。轮换密钥=改 env 并同步设备侧。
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
  启动（P1-17，BMPUSHSECRET/BMMETRICS_TOKEN 占位同理）。请遵守上面的引号规则；不要 `source` 这个文件。
- 前端：rust-embed 内嵌单二进制，install/Docker 不再随包 static，
  unit/镜像不设 BMSTATIC（P1-16）；BMSTATIC 仅经 env 文件作
  外部目录覆盖（install.sh --static 热替换 UI/调试）。
