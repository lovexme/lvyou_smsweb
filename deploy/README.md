# 绿邮管理台部署指南 · v5.9.10

> 全新安装且未预设密码时，使用 NAS 地址或域名/反代即可打开[首次设置](#首次设置)向导，无需 SSH 或读设置码。升级请保留原数据卷和数据库路径，使用原 UI 密码登录。如果升级后出现首次设置页面，先停服检查挂载。

[面板安装](#面板安装) · [首次设置](#首次设置) · [升级与回退](#升级与回退) · [故障排查](#故障排查) · [Docker 构建与外部卷部署](#docker) · [systemd](#systemd-安装生产)

## 安装前确认

| 设置 | 取值 |
|---|---|
| Web 端口 `SERVER_PORT` | 默认 `8000`。可选 1–65535，非 root 容器建议用未占用的高位端口，例如 `18080` |
| 首设方式 `BMSETUPMODE` | 默认 `open` 直接引导；`lan` 限内网直连；`code` 需一次性设置码 |
| 登录密码 `BMUIPASS` | 可预设至少 8 个字符且非纯空白的随机强密码，拒绝 `admin` 和已知占位值。全新空库可留空，按[首次设置](#首次设置)操作。已有密码在网页「设置」里修改 |
| 在线判定窗口 `BMHEARTBEATWINDOWSECS` | 默认 2700 秒，须为正整数；设备最后一次活动超过窗口后显示离线 |
| 后台探活间隔 `BMPROBEINTERVALSECS` | 默认 2400 秒，可设为 0 关闭；启用时应小于在线判定窗口，留出处理余量 |
| 默认设备范围 `BMSCANCIDR` | 单个私有 IPv4 或私网网段（/22 至 /32）。留空时参考可用网卡。该值只设置默认范围，不会启动扫描 |
| 防止旧库丢失 `BMREQUIREDB` | 默认 `0`。仅已有 Rust 面板登录数据的用户可设为 `1`，数据库缺失、空库或缺少初始化记录时拒绝启动 |
| 数据卷 | 容器内挂载目录为 `/var/lib/lvyou-smsweb`，默认库为其中的 `data.db`。挂载整个目录以保留 SQLite 辅助文件和快照 |

仅在可信内网部署。程序监听所有 IPv4 接口，有条件时同时监听 IPv6。Linux Host 网络直接使用宿主端口，端口映射不生效。环境变量变更后需保留原卷、重建容器。单击“重启”不会应用新配置。

面板把 `SERVER_PORT`、`BMPORT`、`BMUIUSER`、`BMTOKENTTL` 或 `BMCTRLTIMEOUTMS` 留空时，服务会沿用配置文件中的有效值或默认值。显式的错误数值仍会报错。`BMDB` 要指定持久化的数据库文件路径，服务拒绝空路径、`:memory:` 和 `file:` URI。升级前请核对旧库所在位置。

配置模板见 [env.example](env.example)。配置文件权限设为 0600，不提交，不用 `source` 执行。Compose 的 `.env` 对未加引号和双引号的值会做变量插值，含 `$` 的值可用单引号。面板的普通环境变量输入框直接填原值。程序读取 `BMCONFIG` 时剥离一层成对的单引号或双引号，不做变量插值。`docker run --env-file` 会保留引号，不要照搬 Compose 引号。跨方式部署可选长随机字母数字密码。容器内 `BMCONFIG` 必须指向另行挂载且运行用户可读的文件。进程环境优先：模板未填的可选变量不生成默认空值。一般键显式留空视为未设置，保留 `BMCONFIG` 配置文件中的非空值并在启动日志告警（含 `BMUIPASS`，空值不会覆盖文件口令）；例外是安全开关与密钥类（`BMINSECURE_DEFAULT_PASSWORD`、`BMDEVALLOWLOOPBACK`、`BMPUSHSECRET`、`BMMETRICS_TOKEN`），显式留空即关闭/清除配置文件中的值。模板与镜像已经给 `BMDB`、`SERVER_PORT` 等设置默认环境，要改这些值请直接用项目变量，并确保持久化挂载与镜像健康检查一致。执行 Docker Compose 时，当前终端已导出的同名变量仍可能优先于 `--env-file`；先核对卷名、数据库路径、端口和保护开关，不要把完整渲染结果或容器环境发给他人，以免泄露口令。文件配置中一旦开启 `BMREQUIREDB`，不能从环境静默关闭；如发现冲突请核对原数据卷并统一两处设置。

## 面板安装

固定 `:5.9.10` 标签用于复现初次正式发布快照，不覆盖既有镜像。同版本 main 维护修复通过双架构校验后，`:latest` / `:main` 更新为当前镜像；可用 `:sha-<完整提交SHA>` 或镜像摘要锁定具体修复版本。同版本升级不会自动创建跨版本迁移快照，务必提前手动备份完整原数据目录；旧镜像和原数据备份应保留以备回退。

适合在 Linux NAS、1Panel 等平台**全新安装**，支持哪些架构以镜像清单为准。发布目标为 Linux AMD64 和 ARM64。只选下面一种方式。升级请跳过新建卷，先看[升级与回退](#升级与回退)。

1. **直接拉取镜像**。填写 `lovexme/lvyou-smsweb:5.9.10` 或 `ghcr.io/lovexme/lvyou_smsweb:5.9.10`，也可选择验证后的 latest，推荐选择 Host，按需设置上表环境变量。创建独立持久卷并挂到上表目录。若用宿主机文件夹，确保容器 UID/GID 1000:1000 对该目录有读写和进入权限。保留默认入口与运行用户，初次关闭自动重启。若面板未显式选卷，镜像可能得到匿名卷；重建、更新或复制容器前先确认原卷名称及数据，不要用新匿名卷替换。优先使用自己命名的卷。绑定 NAS 目录时检查父目录可进入、目录可写及 UID/GID 或 NAS ACL；不要改为 root 或向所有人开放权限。
2. **纯镜像编排**。将 [Host 模板](compose.panel.yml) 或 [Bridge 模板](compose.bridge.yml) 粘贴至面板编排页面。全新安装时，项目环境变量 `BMUIPASS` 可留空。模板默认固定正式发布快照，需要维护修复时显式设项目变量 `LVYOU_IMAGE` 指向已构建的 `:latest` 或具体 SHA 标签。模板已将 `BMHEARTBEATWINDOWSECS` 与 `BMPROBEINTERVALSECS` 从面板项目变量传入容器。这份文件不依赖源码或 `env_file`，默认自动创建或复用 `lvyou-panel-data`。新装前确认该卷名未被其他实例占用。附加应用变量需在服务的 `environment` 中显式声明。面板若不支持项目变量插值，请改用直接拉取方式。

安装完成后，用浏览器访问 `http://<服务器内网IP>:8000/api/health`。Bridge 模板默认改用 `18080`，其余情况填实际访问端口。确认 `version` 为 `5.9.10`、`db` 为 `ok`，再去首页设置密码或登录。重建并保留卷后，复核原数据仍在。

两份 Compose 模板默认 `on-failure:3`，异常退出最多重试三次，Docker 服务重启后不会自动拉起。确认运行正常且需要开机启动时，设置 `LVYOU_RESTART=unless-stopped`，重建容器。面板直接创建的容器则修改面板的重启策略。

若只是排查设备间歇显示离线，可在一套测试部署中试用 `BMPROBEINTERVALSECS=600`（10 分钟），保持 `BMHEARTBEATWINDOWSECS=2700`（45 分钟），重建后观察；项目默认仍为 2400 / 2700 秒。短间隔会增加设备请求量，不宜不加区分地用在所有实例上。

### 使用 docker run 直接安装

请参考[主 README 命令行新装示例](../README.md#命令行直接安装全新空库)。命名卷最省心；若确实要挂宿主目录，例如 `/root/lvyou-smsweb-data`，确保该目录已专为本实例创建、容器 UID/GID 1000:1000 能读写后，使用 `-v /root/lvyou-smsweb-data:/var/lib/lvyou-smsweb`。默认数据库位于后者的 `data.db`。无需设置 `SERVER_HOST`；当前服务本身监听 IPv4，并在支持时监听 IPv6。

以前的 `-v /root/lvyou-smsweb-data:/opt/board-manager/data` 并不会改变镜像默认数据库路径；除非显式配置了对应的 `BMDB`，实际库可能存于匿名卷。已有部署**先确认真实 `BMDB` 和挂载**并备份，再按升级流程复用实际卷；不要通过清库或重新初始化来修复路径错误。若旧容器已删除，先检查原有 Docker 卷，不要清理未使用的卷。

## 首次设置

仅在 **全新空库、未预设 `BMUIPASS`** 时使用以下流程。若已设置强密码，直接输入预设 UI 密码登录，不需要用户名。旧库仍用原密码，修改环境变量不会重置密码。**升级后意外出现首次设置页面时，立即停服并检查原卷与 `BMDB`，不要继续初始化。**

1. 容器启动后，用浏览器打开管理台。Host 默认 `http://<NAS内网IP>:8000`，Bridge 默认 `http://<NAS内网IP>:18080`；也可使用已有 HTTP(S) 域名/反向代理。反代请将应用部署在域名根路径（或专用子域），自定义端口按实际配置填写。 常见反代无需额外首设配置。若代理改写 `Host`，旧浏览器或 HTTP 环境可能不提供同源请求元数据，请保留原 `Host` 或通过 `X-Forwarded-Host` / 单跳 `Forwarded` 传递公开域名。
2. 页面会直接进入引导，核对部署提示后设置并确认至少 8 个字符的 UI 密码。默认不需要 SSH、不需要文件管理器，也不要求设置码。
3. **请立即完成：默认免码首设不认证访问者身份。初始化前任何能访问管理台的人都可能先设置管理员密码。** 不要分享未初始化地址；需要防止抢占时，启动前预设强密码、启用 `BMSETUPMODE=code` 或先限制反代的访问权限。正式对外使用建议 HTTPS。完成后初始化入口随数据库永久关闭。

### 核对当前首设模式

在管理台相同地址打开 `/api/setup/status`，`mode` 分别为 `open`（开放首设）、`lan`（内网保护）、`code`（带码），已完成设置或无法识别时为 null。旧的 `code_required:false` 不能区分前两种模式。原生安装请核对实际启动版本及其配置文件，升级应保留原数据与配置。

### 使用 IPv6 首设

- Host 模式下，在同一可信局域网用 `http://[<NAS的IPv6地址>]:<SERVER_PORT>/` 打开，把尖括号占位符替换为实际值，保留地址两侧方括号。容器还需实际启用 IPv6 监听，可从面板日志核对。
- ULA（本地 IPv6）仍可用于内网直连。默认 `open` 支持可访问的 IPv6 地址及域名，内网保护模式仍核对实际连接与同链路 IPv6 路由。升级默认保留历史保护；如果旧库确认尚未设置管理员，部署管理员可明确选择 `BMSETUPMODE=open` 后重启（仅对确认未初始化的 LAN 待设置库有效，风险同全新开放首设），已初始化库和已有设置码的库不会转换。
- Bridge 模式取决于宿主机是否正确发布 IPv6 端口；默认免码不要求容器识别宿主网段。已有数据库不需要重新初始化。

### 可选设置码模式

全新安装且未预设密码时，可在启动前设置 `BMSETUPMODE=code`，可通过可访问的管理台地址完成首设，建议先限制访问并启用 HTTPS。

1. 在 NAS 文件管理器中打开已挂载数据目录内的 `data.db.setup-code`。使用命名卷时，可在 NAS 终端运行下面的命令，容器名按实际情况替换。

   ```sh
   docker exec lvyou-smsweb cat /var/lib/lvyou-smsweb/data.db.setup-code
   ```

   如果自定义了 `BMDB`，在完整数据库文件名后加 `.setup-code`，即 `<BMDB>.setup-code`。systemd 默认用 `sudo cat /var/lib/lvyou-smsweb/data.db.setup-code`。仅管理员应有权读取设置码，请勿分享、截图或贴入日志。文件默认 0600；若 NAS 文件管理器打不开，请用有权限的容器终端（镜像默认用户）读取，或仅在确认是全新空库时改用预设强密码，不要放宽文件权限。
2. 在页面输入文件中的 32 位十六进制一次性设置码。验证后核对部署信息，设置并确认至少 8 个字符的 UI 密码。完成前重启服务会换码，请重新读取文件。完成后设置码失效，无法用来找回密码。若写入设置码失败，先停止重复重启，保留原卷并核对目录权限/剩余空间；修复后重建仍指向原卷并重新读取当前码。断电后若已有密码可登录，不要再用残留码；核对这是原库后可清理失效的侧文件。若用反向代理，请先配置可信网段和 HTTPS，不要直接暴露 HTTP 首次设置或把设置码放入 URL。

网页为单管理员密码模式，无需设置账号。已有部署的 `BMUIUSER` 可保持不变，仅用于旧 API 及内部审计身份。服务监听端口由 `SERVER_PORT` 指定。网页端口助手只提供配置建议，不会更改容器或宿主机。Host 模板修改 `SERVER_PORT`，Bridge 模板修改 `LVYOU_HOST_PORT` 并保持容器内 `SERVER_PORT=8000`。更改配置后保留数据卷并重建容器。正在首次设置时建议先完成设置，再改端口。

### 在网页调整探活间隔

登录后打开「系统设置 → 在线探活」。可以选择常用间隔、自定义整分钟数、关闭，或恢复「跟随部署配置」。网页保存后的设置存入 SQLite 数据卷，优先于部署变量，不必重启；跟随部署时仍以 `BMPROBEINTERVALSECS` 为准。网页自定义至少 5 分钟，且必须短于 `BMHEARTBEATWINDOWSECS`。如果后来缩短了部署窗口，原设置不再有效时先回退到部署间隔，设置页会提示原因。

连接失败或超时时，先等待 2 秒重试一次。仍失败且最近在线的设备在常规轮结束后再复查一次，默认等待 60 秒，短窗口按剩余时间缩短。调整设置或下一轮到期会取消剩余复查。认证失败不会反复重试。上轮统计保存在数据库，手动刷新统计不会访问设备。若整轮耗时超过在线窗口余量，仍可能短暂显示离线。

默认仍是每 40 分钟探活、45 分钟判离线。设置页按当前设备数估算未含重试的每小时请求量；单轮最多 16 台并发，不叠跑下一轮。整轮过慢时会延后下轮，不追补挤压设备。设备较多时先留原间隔；若需要试 20 分钟等更短的间隔，先对照一轮耗时和容器日志。

## 镜像发布与核验

推送到 main 且 Cargo 版本升高时，两条流水线各自在完成双平台检查后核对同一提交的 Git 版本标签。已存在的正式镜像标签会跳过发布。构建记录提供每个仓库的镜像摘要，生产环境可用 `镜像名@sha256:摘要` 固定制品。请在更新前确认仓库已有所需版本和平台。手动构建不会替换正式版本号，浮动标签仅在提交仍为 main 最新提交时更新。

## 在 NAS 上选择扫描网段

Linux 新装推荐 [Host 模板](compose.panel.yml)。Host 使用宿主机端口，不要再发布同一端口。单独拉取镜像时请在面板选择网络模式，环境变量 `BMNETWORKMODE` 只供显示。升级时保留原网络和端口即可。

如果继续使用 [Bridge 模板](compose.bridge.yml)，用 `LVYOU_HOST_PORT` 指定访问端口，默认 18080 映射到容器内 8000；可设置 `LVYOU_HOST_IP`（IPv6 请使用方括号，如 `[::1]`） 为 NAS 已配置的可信内网 IP，只在该地址发布，未设置则按 Docker 的全部接口默认行为。Host 模式仍由服务监听全部接口，需由宿主防火墙限制。单独创建容器时手工发布 `18080:8000` 并设置 `SERVER_PORT=8000`。如需设备回传，请填写板子能访问的 NAS 内网地址和宿主机映射端口，检查防火墙和网段是否冲突。

1. 打开「设置 → 关于与部署诊断 → 重新检测」。网卡推测可能受虚拟网桥、VLAN 和宿主机设置影响。挂载检测无法确认卷名或更新后是否复用。面板不会读取 Docker socket。
2. 在设备页点「扫描」。先填已知在线的单台板子 IPv4。设备端口默认 80，连接超时默认 600 毫秒，可在高级设置中调整。单台 IP 可填自定义设备账号和密码。通过验证后凭据随设备保存到服务器，浏览器只在当前标签页记住已提交的范围。
3. 选择板子所在私网。例如地址为 `192.168.31.25`、掩码为 `255.255.255.0` 时可填 `192.168.31.0/24`。多网卡或 Bridge 可用 `BMSCANCIDR` 指定默认值。设备或页面地址推算的 /24 需自行核对，公网域名和 IPv6 不能推算家庭网段。
4. 自动选择会跳过常见容器虚拟网卡。多网段、无可用地址或无法确认容器网络时需要手动选择。程序不会遍历全部私网，也不会自动修改容器网络。可在上次扫描结果中区分连接失败、超时、设备不匹配和认证失败。未找到设备的地址数不等于离线设备数。

## 升级与回退

5.9.10 在迁移原有数据库前，将经过校验的 SQLite 副本写到 `<BMDB>.backups/upgrade-5.9.10-*.sqlite`。副本包含已提交的 WAL 数据。请给卷留出至少一份数据库副本和临时空间。该副本与定时备份分开保留，迁出并校验后由管理员决定何时清理。同一版本正常重启不会重复复制；拉取同版本维护镜像也不会因为镜像变化而自动创建跨版本迁移快照，请先手动备份。备份失败时检查目录写权限、可用空间和日志，勿删除原库或跳过校验。

已有数据库在 NAS 的共享 ACL 下若可以读写、但服务用户无法把文件权限收紧至 0600，服务会记录涉及的具体文件和实际权限后继续。请由管理员核对数据库及 WAL/SHM 的 ACL，或在停服备份后改用私有命名卷；不要改成 root 或放宽目录权限。新建空库要求可设为 0600，数据库路径需直接指向卷内普通文件，不支持符号链接。

已在使用 Rust 面板并设置过登录密码的用户，建议升级时加入 `BMREQUIREDB=1`，尤其是飞牛面板直接点击更新的部署。这个开关会拒绝缺失或未初始化的库，但无法辨别另一套已初始化的库。仍须核对原卷。旧设备库第一次迁移需要新建登录设置时，先做独立备份并保持此开关关闭，提供新的强口令。

1. 核实原数据库路径 `BMDB` 和原部署配置。停写并备份数据库，保存到独立目录，保留原镜像或原程序及环境文件。SQLite 正在使用 WAL 时，请用[在线备份说明](../docs/upgrade-5.5.md#升级前)或停服后复制完整数据目录。
2. systemd 用户保留旧环境和数据目录，按下文更新程序。若设置了 `BMSTATIC`，请同步更新外部前端或移除覆盖。若以前显式设置过在线判定窗口，检查它与新版本的默认值是否相符。
3. Docker 用户在停掉原容器前运行以下命令，确认挂载类型及数据卷名。过去的 Compose 默认通常是 `deploy_lvyou-data`，项目名不同则前缀不同。旧版直接运行通常是 `lvyou-data`。以实际输出为准。

```sh
docker inspect --format '{{range .Mounts}}{{println .Type .Name .Source .Destination}}{{end}}' lvyou-smsweb
```

4. 使用源码版 Compose 时，如挂载类型是 `volume`，在保留的 `deploy/.env` 中填写 `LVYOU_DATA_VOLUME=原卷名`。用 `docker volume inspect 原卷名` 核实。5.5 将已有卷作为外部卷使用，找不到卷时停止启动。升级不要创建新卷。若为 `bind`，沿用原有的宿主目录挂载，替换 Compose 的服务挂载并移除文件底部的外部卷声明。保留原有的自定义数据库路径。
5. 停止旧服务。使用原 Compose 项目名重建容器。若从直接运行切换到 Compose，可先重命名已停止的同名旧容器以免冲突。按下文 Docker 章节只执行构建或拉取和启动步骤，跳过新装初始化。不要执行带 `-v` 的清理操作。
6. 检查健康接口返回 `5.9.10`，刷新网页后再操作设备。旧版删除请求缺少设备实例标识时会被拒绝。核对设备、收件箱和配置历史，详见[升级注意事项](../docs/upgrade-5.5.md)。若出现空库，立即停止服务并检查挂载及数据库路径。回退前另存升级后的数据库，恢复旧镜像、原配置和升级前独立数据库副本。升级后的新增数据不在旧副本中。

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
| 找不到设置码或提示失效 | 默认免码向导不生成设置码。页面显示带码模式时（包括升级前待设置码库）查看 `BMDB` 同目录，待设置时重启会换码；旧库或预设密码的实例直接登录 |
| 能打开页面但无法登录 | 确认原密码和原数据卷，旧库仍使用此前密码。检查 Compose 变量插值是否改变了首次密码 |
| 管理台可访问但没有设备 | 健康检查只确认管理服务和数据库。先确认 Host 模式，以及宿主机是否能连到设备所在的内网。多网卡时确认选的是设备网段；跨 VLAN 时需已有路由和放行规则，Host 网络不会绕过隔离 |
| 设备能找到但会间歇显示离线 | 核对后台探活是否关闭、探活间隔是否小于在线窗口；更改面板变量后保留原卷并重建容器 |

## Docker

以下命令在本版源码根目录执行。使用 Linux 和 Docker Compose v2。host 网络直接监听宿主端口，默认 8000。两种镜像来源共用 `deploy/.env` 与同一外部卷。

仅全新安装需要初始化文件和数据卷。请确认计划创建的卷名未被占用。下方创建卷的命令与 `LVYOU_DATA_VOLUME` 必须使用同一名称。

```sh
test -e deploy/.env || (umask 077 && cp deploy/env.example deploy/.env)
# 编辑 deploy/.env，核实 LVYOU_DATA_VOLUME 和镜像来源。新装可预设 BMUIPASS 强密码
docker volume create lvyou-data  # 如已改 LVYOU_DATA_VOLUME，用对应新卷名
```

**从源码构建**需要能够下载依赖。先在 `deploy/.env` 设置 `LVYOU_IMAGE=lvyou-smsweb:5.9.10-local`，避免覆盖本地拉取的正式镜像标签。新装可留空 `BMUIPASS`，启动后按[首次设置](#首次设置)完成初始化。

```sh
docker compose --env-file deploy/.env -f deploy/docker-compose.yml config --quiet
docker compose --env-file deploy/.env -f deploy/docker-compose.yml up -d --build
```

**预编译镜像**请先确认 5.9.10 包含目标平台。如已设置本地构建的 `LVYOU_IMAGE`，请先切换到相应仓库的标签。默认地址为 `lovexme/lvyou-smsweb:5.9.10`。如用 GHCR，在 `deploy/.env` 设置 `LVYOU_IMAGE=ghcr.io/lovexme/lvyou_smsweb:5.9.10` 并同步替换以下第一条命令中的镜像地址。拉取失败时不要继续运行旧镜像。

```sh
docker buildx imagetools inspect lovexme/lvyou-smsweb:5.9.10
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
sudoedit /etc/lvyou-smsweb/env         # 核对配置，可预设 BMUIPASS 强口令（保持 0600）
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
用户、不装包、不启用服务。全新空库未预设 `BMUIPASS` 时见[首次设置](#首次设置)。
预设为 `admin` 或已知占位值时拒绝初始化，unit 的 StartLimit 会限制重试。
默认使用二进制内嵌前端，unit 不设置 `BMSTATIC`。指定 `install.sh --static DIR` 会安装外部前端文件；首次生成配置时会一并设置 `BMSTATIC`，但已有配置文件不会被修改。要在已有安装上启用外部前端，请手动设置 `BMSTATIC` 为实际静态目录；要恢复内嵌版本，请删除或清空已生效的覆盖项，并确认 unit 和 drop-ins 没有另行设置。更新程序时应同步更新外部前端，否则新后端仍可能显示旧页面。

改密：BMUIPASS 只在首次初始化时生效；之后在 UI 改密
（`POST /api/change-password`），改 env 不改已初始化口令。
改端口等其他变量：改 env 后 `systemctl restart lvyou-smsweb`。

## systemd 升级与回滚

以下命令适用于默认布局。安装前先在本机查看实际载入的 unit、drop-ins 和启动路径：

```sh
systemctl show lvyou-smsweb -p FragmentPath -p DropInPaths -p ExecStart
sudo systemctl cat lvyou-smsweb
```

检查生效的 `EnvironmentFile`、`BMDB` 和 `BMSTATIC`，不要分享可能包含凭据的 unit 内容。若使用自定义 unit、前缀、环境文件或数据路径，请按实际布局升级；不要直接用默认模板覆盖。保留所有 drop-ins，并在升级前安全备份旧程序、unit、drop-ins、环境文件和数据库。

先暂停写入并备份，再停止服务。以下为默认布局的升级示例：

```sh
sudo systemctl stop lvyou-smsweb
sudo deploy/install.sh --binary /path/to/new/lvyou-smsweb-rust
# 只对确认使用官方默认 unit、且已备份该文件的部署执行下一行：
sudo install -m 0644 /opt/lvyou-smsweb/systemd/lvyou-smsweb.service /etc/systemd/system/lvyou-smsweb.service
sudo systemctl daemon-reload
sudo systemctl start lvyou-smsweb
curl -fsS http://127.0.0.1:8000/api/health
```

`install.sh` 只在前缀内生成 unit，不会替换 systemd 实际载入的 unit 或 drop-ins。自定义部署应先把新模板适用的改动合入自己的 unit，再执行 `daemon-reload`。升级后再次检查 unit 路径、预期版本、旧账号、设备和历史数据；自定义端口替换示例中的 `8000`。重复安装相同二进制会跳过替换；已有 env 内容不会覆盖。

**在线数据库备份（包含已提交的 WAL 数据）：**使用 SQLite 的 `.backup`，不要只复制运行中的主库。以下示例会创建权限受限的独立目录和新备份文件。把 `/独立磁盘/已有私有目录` 与数据库路径换成实际值，先准备目标目录，并确保执行者有权限访问两处：

```sh
(
  umask 077
  backup_dir=$(mktemp -d '/独立磁盘/已有私有目录/lvyou.XXXXXXXX') || exit
  backup_db="$backup_dir/data.sqlite"
  sqlite3 /var/lib/lvyou-smsweb/data.db ".backup '$backup_db'" || exit
  test "$(sqlite3 -readonly "$backup_db" 'PRAGMA integrity_check;')" = ok || exit
  printf '已校验备份：%s\n' "$backup_db"
)
```

备份含口令哈希和设备凭据，按私有文件保管。首次升级自动生成的保护快照在原盘，不能替代离盘备份；在切换前核对恢复副本能读取，切换期间发生的新增记录不会进入旧备份。

**回滚：**先停服并另存升级后的数据库。选用相互匹配的旧程序、旧 unit/drop-ins、旧配置和升级前数据库副本。除非已经验证旧版兼容当前数据库，否则不要只换二进制。恢复库应放入独立数据目录并配好原服务用户的权限，不要混用旧 WAL/SHM。默认布局可借助同目录临时文件原子换回二进制：

```sh
sudo systemctl stop lvyou-smsweb
sudo sh -eu -c '
  dest=/opt/lvyou-smsweb/bin/lvyou-smsweb-rust
  tmp=$(mktemp "$dest.rollback.XXXXXXXX")
  cleanup() { rm -f "$tmp"; }
  trap cleanup EXIT
  install -m 0755 "$1" "$tmp"
  mv -f "$tmp" "$dest"
' sh /path/to/verified-old-binary
# 恢复或切换配套数据库和配置，以及旧 unit/drop-ins 后：
sudo systemctl daemon-reload
sudo systemctl start lvyou-smsweb
```

## 卸载

以下命令仅适用于官方默认布局。先核对生效 unit、`BMDB`、环境文件与备份实际位置。自定义前缀可能把配置和数据放在程序目录内；不要直接递归删除自定义前缀或仍承载数据的目录。先备份数据库和配置，再决定仅删除哪些程序文件。

保留数据（只停服务、删程序，env 与 DB 留待重装接管）：

```sh
sudo systemctl disable --now lvyou-smsweb
sudo rm /etc/systemd/system/lvyou-smsweb.service
sudo systemctl daemon-reload
sudo rm -rf /opt/lvyou-smsweb
# 保留：/etc/lvyou-smsweb/env、/var/lib/lvyou-smsweb/
```

彻底删除默认布局下的配置、数据库及本地备份（不可撤销）。需另行核实外部备份和自定义路径，不要盲删；只有确认 `lvyou` 用户未被其他服务使用时才删除该用户：

```sh
sudo systemctl disable --now lvyou-smsweb
sudo rm /etc/systemd/system/lvyou-smsweb.service
sudo systemctl daemon-reload
sudo rm -rf /opt/lvyou-smsweb /etc/lvyou-smsweb /var/lib/lvyou-smsweb
sudo userdel lvyou
# 另行检查自己放的 DB 备份文件并删除
```

## 推送接收部署（可选）

Host 和 Bridge 面板模板均传递 `BMPUSHSECRET`、`BMPUSHRETENTIONDAYS` 和 `BMMETRICS_TOKEN`。旧项目拉取新镜像后仍会使用旧编排，请在服务的 `environment` 下补齐这三项，或在容器环境变量中直接设置所需项。未配置时沿用文件设置，显式清空密钥或令牌会清除对应的文件设置。保留原数据卷并在面板重建容器。仅重启无法更新容器的环境变量。

推送默认禁用。请把至少 32 个字符的随机 `BMPUSHSECRET` 写入项目变量或权限为 0600 的环境文件。重建容器或重启 systemd 服务后回到「推送接入」重新查询。设备侧上报地址使用 `http://<服务器内网IP>:<宿主机端口>/api/push/device`，Host 默认端口为 8000，Bridge 默认端口为 18080，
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
- 配置文件权限保持 0600，遵守上面的引号规则，不要 `source` 这个文件。
  模板与 install.sh 生成的 env 默认留空 `BMUIPASS`。新装请预设强密码或按[首次设置](#首次设置)操作。
  `BMPUSHSECRET` 和 `BMMETRICS_TOKEN` 也不能使用已知占位值。
- 前端：rust-embed 内嵌单二进制，install/Docker 不再随包 static，
  unit/镜像不设 BMSTATIC（P1-16）；BMSTATIC 仅经 env 文件作
  外部目录覆盖（install.sh --static 热替换 UI/调试）。
