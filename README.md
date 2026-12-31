# lvyou_smsweb — 绿邮 X 系列局域网群控（Rust 版）

绿邮 X 系列开发板的局域网群控管理台：扫描发现同网段设备，统一管理双卡号码、短信收发、拨号、WiFi、SIM、OTA 与转发配置。后端 Rust（axum + tokio + SQLite）单进程单二进制，前端 Vue 构建后内嵌进二进制，部署只需一个文件加一份 env 配置。

[5.9.2 至 5.9.11 发布记录、升级注意事项与构建结果](docs/releases.md)

**v5.9.11** 修复 OTA 接口对真机固件的误判：chkNewVer 只回 `hasUpdate`/`newVer`（不带 `curVer`）时，改用设备信息里的固件版本（DEV_VER）作为当前版本，版本比较忽略 `v` 前缀；升级后回读与占位清理同步按归一化比较，不再一律报「设备响应无法确认」或卡在「升级结果未确认」。

**v5.9.10** 号码可加备注，SIM 批量可逐台编辑；批量结果可一键重选失败项，可忽略空卡槽告警，正则与常用短信可存模板；新增新短信浏览器通知、数据库空间统计、推送接入自检与 OTA 升级后自动复查；备份统一到同一页，设备可按筛选结果跨页选中（偏好只存浏览器本地）。

**v5.9.9** 号码可一键复制并直接发起短信或拨号，非设备页顶栏可打开「快捷发送」；收件箱识别验证码并可复制，点「回复」自动选回原接收卡；发送记录可「再次编辑」；设备页支持置顶、排序与卡片/列表切换（偏好只存浏览器本地）。

**v5.9.8** 收纳设备操作和高级诊断，合并备份入口，保留原有导航与链接。批量 SIM 号码默认保持不变，清空必须明确选择并确认。

**v5.9.7** 短信和拨号的发送者标签缩短为「号码 (运营商 · SIM1)」，省去 IP，保留卡槽和原有设备标识。

**v5.9.6** 修复改密时会话过期未跳转、按分钟查询遗漏结束分钟内记录及非法页码回退首页的问题。收件箱、发送记录、审计与备份列表会校验分页响应。

**v5.9.5** 改善深浅主题文字对比度和窄屏长文本换行，统一密码校验与接口错误提示，修复含表情的设备别名及分组长度误判。

**v5.9.4** 修复收件箱翻页失败后重试页码错误、回车重复查询和弹窗焦点丢失，补齐登录、设置与运维操作反馈。

**v5.9.3** 统一列表刷新、重试和分页反馈，修复首次设置加载失败时按钮样式缺失、审计查询失败时旧记录被隐藏的问题。

**v5.9.2** 修复 NAS 面板推送变量未传入、搜索后误标全部短信已读、重发被拒后丢失原请求号和批量操作缺少回执仍显示成功等问题。设备、号码和事件列表在翻页失败时保留原页，推送接入页能识别粘贴地址中的端口。

全新安装且没有预设密码时，打开管理台即可进入引导，设置并确认 UI 密码，无需用户名、SSH 或设置码。已有用户继续使用原密码。**未初始化时，能访问页面的人都可能先设置管理员密码。** 请在可信网络立即完成首设，也可预设强密码或显式选择 `BMSETUPMODE=code`。

> **升级后若看到首次设置，请先停止服务并核对原数据卷和 `BMDB`。** 请勿在空卷上重新设置密码。已有 Rust 面板登录数据时，建议在升级前设置 `BMREQUIREDB=1`。

**已有数据请先看 [升级与回退](deploy/README.md#升级与回退)**，沿用原来的卷和数据库路径。另见 [整库备份与恢复](docs/upgrade-5.5.md#恢复或回退)。

5.6.3 增加实际首设模式诊断，修正原生安装说明。升级保留已有管理员账户及旧首设保护；对仍未设置管理员的旧内网待设置库，只有部署管理员明确选择开放模式才转换，默认不放宽。

**5.6.4** 专门完善原生安装与升级：拒绝不匹配的 ELF 二进制、保护旧程序备份和现有配置、说明安全回滚并补充发布前原生安装冒烟测试。首设及运行功能保持 5.6.3 行为。

## 5.9.10 使用提示

- **号码备注**只保存在当前浏览器（`lvyou.numberRemarks`）；设备备注仍走原有别名接口。换浏览器或清缓存后备注不保留。
- **SIM 逐台编辑**只下发有改动的设备，留空表示清空该卡槽（需要二次确认）；相同改动的多台会合并成一次批量请求。
- **重选失败项**在批量结果区出现，点击后会把勾选精确替换为失败设备。
- **空卡槽告警**只有「未检测到卡」且没有其它问题的告警可忽略，可在告警页「显示已忽略」里恢复。
- **备份与恢复**同页展示设备配置和系统数据库两块，顶部「设备配置 / 系统数据库」按钮只负责定位。
- **OTA 升级**完成后若弹窗保持打开，约 30 秒后自动复查版本；**新短信通知**需在设置页开启并允许浏览器通知（HTTPS 或 localhost）。
- **选择筛选结果**按当前搜索词与分组跨页选中，单次最多 64 台，超出时只选前 64 台并提示。


- **号码页**每行有「复制」「发送」「拨号」；「发送」「拨号」会把该号码当作发送卡带进快捷发送面板，无卡/不可用的号码按钮为禁用状态。
- **收件箱**识别到的验证码会显示为行内「验证码 xxxx」按钮，点一下即复制；「回复」会找回原接收卡，找不到（设备换过卡）时提示手动选择发送卡。
- **发送记录**的「再次编辑」只带回原收件人、原内容和原发送卡，不会自动重发，需自行确认后点发送。
- **设备排序/置顶/卡片列表切换**只保存在当前浏览器，不影响其他管理员或其他设备的显示。

- **收件箱**在搜索后只标记跨页匹配的未读短信，确认框会列出总数和超过保留期的条数。确认期间收到的新短信保留未读。勾选「只看未读」时，展开长短信后可手动点「标为已读」。
- **批量操作**可以跨页选择，展开「核对所选设备」可查看编号、名称、地址及分组，也可以仅保留本页。改变搜索词或分组会取消原选择。看到「未确认」时先核对设备状态，避免重复下发。
- **飞牛、群晖和 1Panel** 使用模板时可以在项目变量中设置 `BMPUSHSECRET`、`BMPUSHRETENTIONDAYS` 和 `BMMETRICS_TOKEN`。旧项目需要同步模板的 `environment` 配置，保留原数据卷并重新部署容器。单独重启不会加载新的环境变量。
- **首次部署**时，可在进入向导后查看网络、存储和监听端口。端口助手会根据 Host 或 Bridge 给出配置示例，具体修改在 NAS 面板中完成。
- **排查部署问题**时，点「重新检测」更新结果。可隐藏虚拟网卡，或复制不含 IP 地址和网卡名的诊断摘要。
- **找不到板子**时，在设备页点「扫描」。先输入一台板子的内网 IPv4，成功后再选板子所在网段。多网卡时请核对候选范围。改过设备密码或端口的板子可在「高级设置」里单独验证。设备发现仅支持私有 IPv4，管理面板仍支持 IPv4 和 IPv6。
- **查看部署状态**请打开「设置 → 关于与部署诊断」。这里区分部署声明和网卡推测，显示扫描范围、挂载迹象、数据库写入检查和 IPv6 监听状态。实际网络模式和卷名以 NAS 为准。
- **升级前**备份完整数据目录。确认已使用原 Rust 数据库的用户可设置 `BMREQUIREDB=1` 防止空卷被初始化。新装保持关闭。升级前副本在数据卷内，仍应另存到独立位置。详见[升级说明](docs/upgrade-5.5.md)。

- **升级后先刷新网页，再选择设备。** 删除设备、批量删除、别名/分组、删除已存 WiFi、基础批量转发与配置备份操作须提交选择时的设备实例标识。旧版网页或脚本缺少标识时会被拒绝，接口调用方请参阅[接口变更](docs/contract.md)。
- **历史记录**按设备实例隔离，无法确认归属的旧短信保留在全部记录中。旧时间线可在「运维中心 → 设备时间线 → 历史设备及未绑定记录」查看。

- **OTA 升级结果未确认**会跨服务重启保留，自动阻止重复下发。稍后重新检查版本；只有确认设备本身已停止升级且版本仍未更新时，才可在待确认结果中点击「核实后解除保护」，此操作不会下发固件升级。
- **批量 WiFi** 回读存在目标 SSID 和设备受理不代表密码已实际生效，需在设备上独立验证；SSID 区分大小写和首尾空格。
- **设备身份冲突**：设备返回明确不同的硬件 ID 时，原登记显示离线且不再下发操作，请重新扫描核实。旧固件未返回硬件 ID 时，地址可达不代表身份已验证。
- **未知短信结果**：先查询原请求和回执；只有核实后明确确认新请求，才重新下发同内容短信。
- **设备列表**中勾选后点击「探活所选」，仅检查这批设备，同时最多 4 台。未确认表示本次没拿到成功响应，在线状态仍按最近成功时间判断。
- **系统设置 → 在线探活**可调整间隔、查看上轮耗时及复查恢复数。默认仍为每 40 分钟探活，45 分钟未成功联系才显示离线。设备多时先观察单轮耗时，再调整间隔。详见[探活设置](deploy/README.md#在网页调整探活间隔)。
- **运维中心 → 设备告警**可开启浏览器通知。登录并保持网页打开时跨页面生效，浏览器通常需要 HTTPS 和通知权限，系统休眠或后台限流会延迟提醒。关闭页面后不会发送通知。
- **运维中心 → 数据库备份**可逐份校验。重启后未校验的旧备份可按需重新检查；「历史备份，可迁移」表示通过快速检查、只缺少已知可迁移结构，并非当前版本的完整格式。校验通过仍应定期演练恢复。

## Docker 管理面板一键安装

**镜像标签说明：** `:5.9.11` 是不可变的正式发布快照。同版本维护修复不会覆盖这个标签；通过验证的 main 提交会发布 `:sha-<完整提交SHA>`，并更新 `:latest` 和 `:main`（版本号仍显示 5.9.11）。本轮推荐使用已完成构建的固定 `:5.9.11` 镜像；如使用浮动标签，先确认构建和推广均已完成。需锁定具体维护构建时使用对应 SHA 标签或镜像摘要。同版本升级不会自动创建跨版本迁移快照，升级前也须手动备份完整原数据目录。

飞牛、群晖、极空间、1Panel、Portainer 等面板可参照下表。请先确认平台支持 Linux AMD64（x86-64）或 ARM64 容器和持久卷。各面板菜单名称可能不同，仅在可信内网部署。

浮动标签推广独立于固定版本构建，并按镜像仓库串行执行。若 main 已前进，旧构建跳过推广；若推广任务被取消或失败，不能仅看构建成功便认定 `latest` 已更新。请核对当前镜像摘要或使用已验证的 SHA 标签，必要时重新运行最新 main 的推广任务。

**全新安装，以下方式二选一。** 已有数据请先看[升级与回退](deploy/README.md#升级与回退)，保留原卷、数据库路径和环境配置。

- **面板编排**。新建 Compose 项目或 Stack，粘贴[Host 模板](deploy/compose.panel.yml) 或 [Bridge 模板](deploy/compose.bridge.yml)，按下表按需设置端口、首次密码和在线判定参数，再部署。默认创建或复用 `lvyou-panel-data` 卷，请先确认该卷名未被其他实例占用。需要同版本维护修复时将项目变量 `LVYOU_IMAGE` 设为已完成构建的 `lovexme/lvyou-smsweb:latest` 或对应 SHA 标签；模板默认固定正式发布快照。
- **直接创建容器**。在面板中拉取下表的镜像，按表填写参数。若面板不支持项目变量插值，建议使用这种方式。

### Docker 管理面板安装参数

| 配置项 | 是否必填 | 填写内容 |
|---|---|---|
| 镜像 | 二选一 | Docker Hub 用 `lovexme/lvyou-smsweb:5.9.11`，GHCR 用 `ghcr.io/lovexme/lvyou_smsweb:5.9.11`；也可选择验证后的 latest |
| 容器名称 | 建议 | `lvyou-smsweb`，同一主机上名称不能重复 |
| 网络模式 | 二选一 | 推荐 `Host`，无需端口映射。保留 `Bridge` 时发布端口并指定板子网段 |
| `BMSCANCIDR` | 可选 | 指定默认扫描范围，例如 `192.168.31.0/24`。仅限自行管理的私有 IPv4 内网 |
| `BMREQUIREDB` | 升级可选 | 设为 `1` 要求原 Rust 数据库存在且已初始化。首次安装默认 `0` |
| `LVYOU_HOST_PORT` | 仅 Bridge 模板 | 宿主机端口默认 `18080`，映射到容器内 `8000` |
| 环境变量 `SERVER_PORT` | Host 模板或直接安装 | 默认 `8000`，可填未占用的端口，例如 `18080` |
| `BMSETUPMODE` | 新装可选 | 默认 `open` 直接引导；`lan` 限内网直连；`code` 需读取一次性设置码 |
| 环境变量 `BMUIPASS` | 新装可选 | 预设随机强密码，禁止使用 `admin` 和已知占位值。全新空库留空时，从网页引导初始化 |
| 环境变量 `BMHEARTBEATWINDOWSECS` | 可选 | 在线判定窗口，默认 2700 秒 |
| 环境变量 `BMPROBEINTERVALSECS` | 可选 | 后台探活间隔，默认 2400 秒，0 为关闭；启用时应短于在线窗口 |
| 容器数据目录 | 持久化必配 | 将可写卷或宿主机文件夹挂到 `/var/lib/lvyou-smsweb`，默认数据库为目录下的 `data.db`（`BMDB`） |
| 运行用户与启动命令 | 保持默认 | 镜像用户 UID/GID 为 `1000:1000`，保留原入口和命令 |
| 重启策略 | 建议 | 直接建容器时首次关闭自动重启或限制重试。Compose 模板默认 `on-failure:3`，异常退出最多重试 3 次 |

**文件夹挂载示例**（直接创建容器时使用）。宿主机目录可选 `/volume1/docker/lvyou-smsweb`，请按实际存储路径替换。容器目录填 `/var/lib/lvyou-smsweb`，权限选读写。确保 UID/GID `1000:1000` 能进入并读写宿主目录。挂载整个目录以保留数据库和快照。

### 命令行直接安装（全新空库）

若想在安装时预设密码并跳过首次引导，可用下面的 Bash 示例。确认容器名和新卷名未被占用；升级请勿照搬新装命令。

```bash
(
  set -e
  docker pull lovexme/lvyou-smsweb:5.9.11
  docker volume create lvyou-data
  read -rsp '设置 UI 随机强密码: ' BMUIPASS; echo
  export BMUIPASS
  docker run -d --pull=never --net=host --restart on-failure:3 \
    -e BMUIPASS -e SERVER_PORT=8000 \
    -v lvyou-data:/var/lib/lvyou-smsweb \
    --name lvyou-smsweb lovexme/lvyou-smsweb:5.9.11
)
```

上述命令在独立 Bash 子 shell 内运行，拉取失败即停止，不会误用本地缓存的旧镜像，密码也不会保留在外层 shell 环境。示例固定为已验证的 `:5.9.11`；如需跟随最新构建再替换为 `:latest`。

有效的预设密码会在新库首次启动时初始化登录凭据，**直接进入登录页，不出现首次引导**。不预设密码才进入向导。已有数据库继续使用原密码。镜像默认持久化目录是 `/var/lib/lvyou-smsweb`，不是旧版的 `/opt/board-manager/data`。若以前挂错目录，实际数据可能在匿名卷内；不要先删除容器，按[升级与回退](deploy/README.md#升级与回退)识别并备份实际数据卷。

### 首次登录与修改配置

1. 浏览器打开 `http://<服务器内网IP>:8000`。Host 用 `SERVER_PORT`，Bridge 用映射到宿主机的端口，模板默认 `18080`。
2. **新装且未预设密码**时，部署后打开管理台（IPv4、IPv6 或已有域名/反向代理），在向导设置强密码。默认无需 SSH 或设置码。IPv6 格式为 `http://[<NAS的IPv6地址>]:<端口>/`；详见[IPv6 首设](deploy/README.md#使用-ipv6-首设)。请立即完成，能访问未初始化面板的人可能先设置密码；需要防抢占时可预设强密码或启用[设置码模式](deploy/README.md#可选设置码模式)。
3. **已预设密码或已有密码**时，直接输入 UI 密码登录，无需用户名。改密请到「设置 → 修改密码」。更改 `BMUIPASS` 不会重置已有密码。升级后意外看到首次设置时先停服务，检查原卷和 `BMDB`。
4. 网页端口助手仅提供配置建议。修改端口、探活等环境变量后，保留原卷并重建容器。只点“重启”不会应用新环境变量。确认运行稳定后，如需随 Docker 服务启动，可将重启策略改为 `unless-stopped`。使用模板时设置 `LVYOU_RESTART=unless-stopped` 并重新部署。

### 启动失败怎么办

可在 NAS 终端运行 `sh deploy/nas-check.sh lvyou-smsweb`，按实际容器名替换。该[只读脚本](deploy/nas-check.sh)显示网络、挂载、镜像与重启计数，按关键词汇总日志，不打印环境变量或日志原文。间隔一分钟再执行一次，查看同一容器 ID 的重启次数是否增长。更新时只换一次 ID 通常是正常重建。

| 现象 | 先检查 |
|---|---|
| 退出或反复重启 | 暂停自动重启，查看容器日志，核对首次密码、端口占用和目录写权限 |
| 提示无法打开数据库 | 核实挂载路径、读写权限及剩余空间，保留原库 |
| 页面打不开 | 核对实际的 `SERVER_PORT`。在访问地址后加 `/api/health`，本版正常时返回 `version` 为 `5.9.11`、`db` 为 `ok` |
| 页面正常但找不到设备 | 确认宿主机能访问设备所在内网，并使用对应网段。Host 模式不会绕过 VLAN 或防火墙隔离 |
| 旧密码不生效或数据为空 | 核对原密码和原卷。发现空库时先停服务，确认原数据库路径后再启动 |

[面板安装详解](deploy/README.md#面板安装) · [更多故障排查](deploy/README.md#故障排查) · [本地构建与外部卷部署](deploy/README.md#docker)

## 界面预览


![仪表盘](docs/images/dashboard.svg)

![号码管理](docs/images/numbers.svg)

![短信收件箱](docs/images/inbox.svg)

![运维中心](docs/images/operations.svg)

> 截图为演示数据（虚构设备与号码），实际界面以部署版本为准。

## 功能一览

- **设备发现与管理**：局域网扫描、分组/别名、在线状态（心跳 + 定时探活 + 扫描三来源派生）、设备详情（WiFi/信号/固件/运营商）、整机与卡槽重启
- **短信**：单个号码发送（每条最多 500 字）、幂等防重发、发送结果跟踪、收件箱（未读/搜索/分页）、设备推送接收
- **通话**：拨号 + TTS、挂机、通话记录与事件中心
- **批量配置**：WiFi 批量下发、SIM 配置、转发/增强转发、批量任务，均带预览绑定与回读验证，失败不假报成功
- **运维**：运维中心、告警、七日趋势、配置备份、审计日志、HTTP 日志只读查看、OTA 检查与升级
- **安全**：默认口令拒绝启动、argon2id 口令哈希、会话 + CSRF、登录限流、敏感信息脱敏、非 root 运行

## 二进制安装

### systemd 服务

从源码构建（需要 Rust stable、Node/pnpm；前端必须先构建，后端编译期嵌入）：

```bash
# 在本版源码根目录执行
cd frontend && npx -y pnpm@10.34.10 install --frozen-lockfile && npx -y pnpm@10.34.10 run build && cd ..
cargo build --release --locked --bin lvyou-smsweb-rust
sudo deploy/install.sh                 # 默认装到 /opt/lvyou-smsweb
sudoedit /etc/lvyou-smsweb/env         # 核对配置，可预设 BMUIPASS 强口令（保持 0600）
sudo useradd --system --home-dir /var/lib/lvyou-smsweb --shell /usr/sbin/nologin lvyou
sudo chown lvyou:lvyou /var/lib/lvyou-smsweb
sudo install -m 0644 /opt/lvyou-smsweb/systemd/lvyou-smsweb.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now lvyou-smsweb
curl -fsS http://127.0.0.1:8000/api/health
```

原生升级前先核对 systemd 实际载入的 unit、drop-ins、配置与数据库路径，并做独立备份。安装脚本只生成 unit，更新官方 unit 后须重新安装并执行 `systemctl daemon-reload`；自定义部署请勿直接覆盖。详见[升级、备份、回滚与卸载](deploy/README.md#systemd-升级与回滚)。

### 直接运行二进制（试用）

```bash
test -e deploy/.env || (umask 077 && cp deploy/env.example deploy/.env)
# 新装可预设 BMUIPASS，或从网页直接设置。BMCONFIG 不做变量插值。
BMCONFIG=deploy/.env BMDB=./data/data.db ./target/release/lvyou-smsweb-rust
```

启动后按配置的端口访问管理台。更多设置见 [配置模板](deploy/env.example)。`BMHEARTBEATWINDOWSECS` 默认 2700 秒，`BMPROBEINTERVALSECS` 默认 2400 秒，设为 0 关闭后台探活。启用时建议探活间隔小于在线判定窗口。

## 注意事项

- 管理台只应在内网使用；需要远程访问请走 VPN 或带 TLS 的反向代理，不要直接做公网端口映射。
- 设备推送接收与第三方转发二选一，切换前先记录设备原配置；推送密钥只放内网。
- 批量写入类操作先单台验证再小批量执行。

---

<details>
<summary>历史开发记录（截至 v5.2.1，旧版本的默认值与验证结论不适用于当前部署）</summary>


# lvyou_smsweb Rust 重写（v5.2.1）

lovexme/lvyou_smsweb（HEAD `8fb613d`）的 Rust 重写。原则：**原版一致优先**，
刻意偏离仅限已确认 P0/P1 的修复，逐项列在下文。阶段 0 已完成架构脚手架：
配置、鉴权/session/CSRF、健康检查、SQLite 初始化、SPA fallback、统一错误。
**阶段 1 已完成** Top 5 与地基（通用 `/ctrl` 客户端、mock 设备、
正则垫片）；**阶段 2 已完成**后端核心功能对等（扫描/短信/拨号/
WiFi/SIM/OTA/转发/批量配置/审计/限流/metrics，cargo test 96 passed，
mock 冒烟含配置回滚，未真机验证，见阶段2报告）。**阶段 3 已完成**
前端 Vue 迁移（F1-F8 修复、Top5/改密/审计 UI、删假图/echarts/
naive-ui）、rust-embed 单二进制嵌入与部署落地（install/systemd/
Dockerfile，Docker 未实跑），cargo test 101 passed。未知 `/api/*` 返回 JSON 404，
不假成功。

**v5.2.1** 为 v5.2.0 多智能体审查 P0 2 项 + P1 17 项修复版：
批量配置预览绑设备身份、扫描无佐证身份 fail-closed、确认门收口、
短信文案语义、会话清理、推送 GET/幂等/脱敏/精确关联、systemd
真 UI、Docker 占位口令拒绝。cargo test 180 passed、前端测试 38/38。
真机未验证，先单机联调再小批量。详见 v5.2.1 修复报告。

**v5.2.0（v1.2）** 新增设备推送接收服务（密钥+私网来源+幂等）、
短信收件箱与发送结果跟踪、通话状态与事件中心、基于心跳的在线
状态（来源 heartbeat/probe/scan）、增强转发配置界面与预览绑定、
接入向导与 UI 一致性专项。推送与第三方转发二选一，开关下发未
真机验证，向导不自动改设备配置。详见 docs/contract.md §9。

**v5.1.1** 为 v5.1.0 独立复核 10 项已复现问题的修复版（WiFi 预览
设备身份、短信丢响应防重发、拨号/挂机受理与完成区分、转发空响应
未确认、双槽无卡、详情状态补齐、删 WiFi 回读核对、HTTP 日志末尾、
OTA 检查与升级区分、末页删除分页），另统一 Docker env 到
`deploy/.env`、health `version` 改为完整三段 `"5.1.1"`。真机未验证，
先单机联调、暂缓批量写入。升级说明见 deploy/README.md
「v5.1.1 修复摘要与升级说明」，清单以集成验证报告为准。

技术栈：axum + tokio（单进程双监听 0.0.0.0 + [::]，替代原版双 uvicorn
进程）、rusqlite（bundled，WAL）、argon2id 口令哈希、HMAC-SHA256 CSRF。

## 配置

环境变量优先，其次 `BMCONFIG` 指向的 `KEY=VALUE` 配置文件。变量名与原版
`backend/config.py` 对齐：

| 变量 | 默认 | 说明 |
|---|---|---|
| `BMUIUSER` | `admin` | 可选旧 API / 审计身份兼容项；网页无需用户名，升级保留原值 |
| `BMUIPASS` | （空，网页首设） | 可预设首次初始化口令；拒绝 `admin` 和已知占位值 |
| `BMDB` | 镜像及 systemd 模板：`/var/lib/lvyou-smsweb/data.db`；裸二进制兼容默认：`/opt/board-manager/data/data.db` | SQLite 路径（父目录自动创建，文件 0600） |
| `BMSTATIC` | （未设） | 未设用二进制内嵌前端；设了以该目录覆盖（热替换 UI/调试） |
| `BMTOKENTTL` | `7200` | 会话 TTL 秒（原版 2h） |
| `BMAUTHCOOKIE` | `board_mgr_auth` | httpOnly 会话 cookie 名，必须为合法 HTTP token 且不同于 CSRF 名 |
| `BMCSRFCOOKIE` | `board_mgr_csrf` | JS 可读 CSRF cookie 名，必须为合法 HTTP token 且不同于会话名；登录、首设完成及 /api/me 返回有效名称用于前端兼容 |
| `BMCOOKIESECURE` | 关 | `1/true/yes/on` 开启 Secure |
| `BMCOOKIESAMESITE` | `lax` | `lax/strict/none`；`none` 必须配 Secure，否则拒绝启动 |
| `SERVER_PORT` | `8000` | 监听端口（原版 start.sh 同名；`BMPORT` 为别名） |
| `BMCONFIG` | （无） | 配置文件路径，env 覆盖文件 |
| `BMINSECURE_DEFAULT_PASSWORD` | 关 | 仅本地开发放行默认口令，启动时打印警告 |
| `BMDEVALLOWLOOPBACK` | 关（阶段 2 新增） | 仅开发 mock 时放行回环设备地址过 SSRF 白名单；生产不开 |
| `BMCTRLTIMEOUTMS` | `8000` | 通用 `/ctrl` 客户端超时（毫秒） |
| `BMPUSHSECRET` | （空=禁用） | 推送接收共享密钥，>=32 字符随机串，只内网 |
| `BMHEARTBEATWINDOWSECS` | `2700` | 在线派生窗口（秒）；旧版曾用 `300` |
| `BMPUSHRETENTIONDAYS` | `90` | 事件和已读收件箱保留天数，范围 0–3650，0 表示关闭清理 |

自定义 Cookie 名称时，`__Secure-`、`__Host-`、`__Http-` 等安全前缀要求 `BMCOOKIESECURE=1`；可读 CSRF Cookie 不能使用 `__Http-` / `__Host-Http-`（要求 HttpOnly）。旧服务未返回有效名称时前端兼容默认 `board_mgr_csrf`。退出时若服务器没有明确确认注销，网页仍会保持本地退出状态，刷新后不会自动恢复旧会话；请按提示重试。

## 已实现接口（阶段 0）

路径/字段对齐原版 `backend/routes/auth.py` 与 `backend/main.py` 中间件：

| 接口 | 说明 |
|---|---|
| `GET /api/health` | 公开。`{status,db,version:"5.1.1",message}`（v5.1.1 起完整三段版本），DB 异常 503 + `db_error` |
| `POST /api/login` | `{password}`（兼容旧 `{username,password}`；显式用户名必须与原配置匹配）→ `{ok,username,expiresIn}`；下发 httpOnly `board_mgr_auth` + `board_mgr_csrf` cookie，token 不进 JSON 体。失败 401，限流 IP 5/60s、单管理员统一 10/600s（只计失败）429，请求体错误 400 |
| `GET /api/me` | `{ok,username,expiresIn}`；未登录/过期 401 |
| `POST /api/logout` | 删会话、清双 cookie，`{ok:true}`；过期也可登出清 cookie |
| `POST /api/change-password` | 设置页改密 UI 已接入（阶段3）。`{current_password,new_password}`（新口令 ≥8 位、非 `admin`、不同于当前）；写新 argon2 哈希、轮换 CSRF 密钥、吊销全部会话并清 cookie，要求重登。需登录 + CSRF |
| SPA fallback | 深链回内嵌（或 BMSTATIC 覆盖）index，no-cache+ETag；hash assets immutable；assets 未命中 404 不 fallback；防目录穿越 |
| 未知 `/api/*` | 登录后 JSON 404 `{"detail":"接口不存在"}`；未登录先 401 |

鉴权：Bearer 头优先、其次 cookie（与原版一致）；cookie 鉴权的写请求
（POST/PUT/PATCH/DELETE）必须带 `X-CSRF-Token` 双提交头，Bearer 豁免。
错误统一 `{"detail":"..."}` + 真实状态码，绝不 200 假成功。

SQLite 表：`sessions`（只存 token SHA-256 哈希）、`settings`（口令哈希、
CSRF 密钥）、`devices`/`rate_events`（按原版 schema 预建，为后续阶段
接管现有 data.db 留兼容面；阶段 0 不写设备数据）。

## 阶段 2 已实现（mock 验证，未真机验证）

地基：通用 `/ctrl` 客户端（token 获取/失效重试、code 解析、批量并发、
审计、危险确认、日志脱敏）、mock 设备 binary、用户正则垫片原型
（`regex` 优先、`fancy-regex` 兜底环视/反向引用、替换语法转换、1s
超时隔离；原型不接批量配置路由）。

Top 5 路由（契约登记 `docs/contract.md` §7，前端接入清单
`docs/frontend-deploy.md` §6）：`GET /api/devices`、
`GET /api/devices/{id}/detail`（`wifilist` 真调 askwfstore，失败带
`wifi_error`）、`POST /api/tel/hangup`、`GET /api/devices/{id}/wifi/store`、
`POST /api/devices/{id}/wifi/delete`、`POST /api/devices/{id}/restart`、
`POST /api/devices/batch/restart`（上限 64、并发 4、错峰、逐台 results、
缺失 id 显式失败）、`POST /api/devices/{id}/slot/{slot}/restart`、
`POST /api/devices/batch/slot-restart`、`GET /api/devices/{id}/stat`
（禁批量轮询）、`GET /api/devices/{id}/card?slot=`（ICCID/IMSI 脱敏）、
`POST /api/devices/{id}/ping`（touch lastSeen、300s 窗口派生
online/offline）、`GET /api/devices/{id}/http-log/switch|count|{index}`
（只读、脱敏、审计；清空不做）。单台失败真实状态码 + `detail` 不假
成功，批量 200 + results 逐台 `ok`；重启/卡槽重启/WiFi 删除需
`confirm:true`。

### mock 设备 binary（开发用，占位说明）

命令名 `mock-device`（阶段 2 地基，全部 mock 假设未真机验证，只用于
本地联调与测试，不得用于生产、不得据其宣称真机兼容）。用法占位，
env 与参数以集成验证为准并回填本节：

```bash
MOCK_PORT=<端口> MOCK_USER=<用户> MOCK_PASS=<密码> MOCK_TOKEN=<token> ./target/debug/mock-device
BMDEVALLOWLOOPBACK=1 BMUIPASS='<强口令>' ./target/debug/lvyou-smsweb-rust
```

## 与原版刻意偏离（P0/P1 修复逐项）

1. **默认口令拒绝启动（P0-2）**：原版 `BMUIPASS` 缺省 `admin` 且校验对
   `admin` 只警告；此处未设置或为 `admin` 明确报错退出（显式
   `BMINSECURE_DEFAULT_PASSWORD=1` 仅本地开发放行）。
2. **改密真正生效（P0-3）**：原版 `lvyou pass` 只改 conf、unit 中旧口令
   继续有效。此处口令哈希存 DB，改密写新哈希 + 吊销全部会话 + 轮换
   CSRF 密钥，重启后旧 env 不覆盖。新增 `POST /api/change-password`
   （原版无改密 API；设置页改密 UI 已接入）。
3. **密码特殊字符不注入（P0-4）**：配置字面解析，不走 shell/sed，见上。
4. **SPA fallback（P0-5 后端半）**：原版刷新 `/static/dashboard` 等深链
   404；此处前端路径回 index，前端守卫三态恢复已修（阶段3）。
5. **失败不假成功（P0-8 契约面）**：所有失败真实状态码 + `detail`，
   未知 API JSON 404。短信/拨号业务假成功待业务路由阶段同契约实现。
6. **token 哈希落库（P1）**：原版 `auth_tokens` 明文存 token；此处
   `sessions` 只存 SHA-256 哈希。副作用：切换后旧 cookie 失效需重登。
7. **CSRF 密钥随机化**：原版由明文口令派生；此处 DB 随机密钥、改密
   轮换。副作用同上，旧 CSRF cookie 失效。
8. **登出始终可清 cookie**：原版过期后 logout 被鉴权中间件挡住；此处
   `/api/logout` 公开、幂等清 cookie。
9. **登录请求体校验**：非 JSON/非字符串字段返回 400（原版部分路径
   500）；限流 DB 异常 fail-closed（原版 fail-open）。
10. **单进程双栈**：原版双 uvicorn 进程共享 DB；此处单进程双监听，
    IPv6 失败降级仅 IPv4 并告警。DB 文件收紧 0600。

未偏离：cookie 名、CSRF 头名、TTL 默认值、健康检查字段（version
自 v5.1.1 起为完整三段，与原版 "5.1" 不同，见上）、
登录/me 响应字段、错误 `detail` 形状、限流阈值默认值、DB 默认路径。

## 架构规划（后续阶段，非阶段 0 依赖）

- **设备 HTTP + Digest**：引入 `reqwest`（rustls、禁重定向）+ 自研
  RFC 7616 Digest（realm `asyncesp`、qop/nc/cnonce、stale 重试），
  必须以真机或录制流量验证固件怪癖（表单体未编码、token 编码体等）
  后才切流。阶段 0 不引入 reqwest，避免未验证行为面与编译成本。
- **用户正则垫片**：`regex` crate 为主 + 替换语法转换（`\1`/`\g<name>`
  → `$1`/`${name}`），环视/反向引用等不支持特性明确报错，必要时
  `fancy-regex` 兜底；切换前需收集存量用户 pattern 样本。
- **rust-embed + 单二进制**：前端 dist 嵌入二进制，`BMSTATIC` 目录
  覆盖保留；配合 SPA fallback 与缓存头（hash 资源 immutable、index
  no-cache）。目标单文件部署，替代脚本安装漏拷一类问题。
- **并发模型**：批量/扫描改 async 并发 + 取消 + 部分结果；SQLite
  单连接 Mutex 在阶段 0 足够，业务阶段评估连接池/`spawn_blocking`。

## 阶段 2 已实现（2026-12-14，mock 验证未真机）

扫描（私网校验/限流/可取消/真实进度/凭据正确落库）、设备
groups/numbers/alias/group/删除、短信（幂等/不假成功）、拨号+TTS、
批量 WiFi（preview 快照绑定+回读验证）、SIM（回读一致才回写）、
OTA（强确认/超时 unknown）、批量配置读/预览/写/预设（正则垫片、
预览快照、写前快照、回滚必检、默认打码）、转发/enhanced-forward、
审计查询、原子限流、metrics（默认关）。cargo test 96 passed。
推送接收端为 v1.1。

## 阶段 3 已实现（2026-12-14，本地/mock 验证未真机）

前端 Vue 整体迁移：登录（单密码、密码不 trim）、Dashboard、
号码（直达拉数据、单分页）、设置（改密、health 版本、审计列表）；
F1-F8 全修（401 不递归、提示挂 App 根、快捷键不吞输入且删 Delete、
会话三态恢复、查 ok 不假成功、删死代码）；删假趋势图/echarts/
naive-ui/Google Fonts，Dashboard chunk 509kB→61.47kB（gzip
174→21.65kB），dist 总量约 320kB。Top5 UI 全接入（挂机、WiFi
回读/删除、整机/卡槽重启强确认、stat/card/ping、http-log 只读），
阶段2契约 UI 接入（preview_id、OTA unknown、短信幂等、扫描取消）。
rust-embed 单二进制（release 13M，移走 dist 仍 serve 真 UI 已实证），
BMSTATIC 外部覆盖保留。部署：install.sh（临时前缀全流程冒烟）、
systemd 非 root 沙箱（verify 过、security 1.5）、Dockerfile/compose
（本机无 docker 未实跑）。cargo test 101 passed。未验证：真机、
浏览器 UI 实测、Docker 构建。详见阶段3报告。

</details>
