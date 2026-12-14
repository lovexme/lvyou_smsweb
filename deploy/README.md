# 部署说明（systemd / Docker）— v5.4.0

单进程单二进制 `lvyou-smsweb-rust`（双栈监听 0.0.0.0 + [::]），非 root
运行，密码只进 0600 的 env 文件，永不进 unit/argv/镜像。变量全集见
`env.example`（与 `src/config.rs` 对齐）。

## systemd 安装（生产）

```sh
cargo build --release --locked --bin lvyou-smsweb-rust   # 或用发布包二进制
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

## Docker

env 文件统一为 **`deploy/.env`**（与 `docker-compose.yml` 同目录）。
v5.1.0 旧说明让在源码根创建 `.env` 是错的：compose 的 `env_file`
相对路径按 Compose 文件所在目录解析，找的是 `deploy/.env`；而
`${...}` 插值读 `--env-file` 指定的文件（不给则找项目目录 `.env`），
两处可能读到两份。所有 compose 命令显式带
`--env-file deploy/.env`，保证同一份。从源码根目录（发布包的
`source/`）执行：

```sh
cp deploy/env.example deploy/.env && chmod 600 deploy/.env
# 编辑 deploy/.env，填 BMUIPASS 强口令（模板为空值；空/admin/
# 已知占位值如 CHANGE_ME_STRONG_PASSWORD 后端拒绝启动）
docker compose --env-file deploy/.env -f deploy/docker-compose.yml config --quiet
docker compose --env-file deploy/.env -f deploy/docker-compose.yml up -d --build
curl -fsS http://127.0.0.1:8000/api/health   # version 应为 "5.4.0"
```

`config --quiet` 只校验配置不启动：`deploy/.env` 缺失或未设
BMUIPASS 时应直接报错，先修好再 `up`。已有 v5.1.0 的源码根 `.env`
的，把它移到 `deploy/.env` 并保持 0600，不要两处各放一份。

host 网络（扫描局域网必需）：容器与宿主同网段，`ports` 映射无效，
服务直接占宿主 `SERVER_PORT`（默认 8000），暴露面由宿主防火墙控制。
数据在命名卷 `lvyou-data`；升级 = 拉/建新版本 tag（v5.4.0 镜像
`lvyou-smsweb:5.4.0`）重建容器，回滚 = 换回旧 tag，卷不动。彻底
卸载加删卷（同样带 `--env-file`）：
`docker compose --env-file deploy/.env -f deploy/docker-compose.yml down -v`（删 DB）。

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
identity_unconfirmed），升级前备份 DB；当前 health version 为 "5.4.0"。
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
