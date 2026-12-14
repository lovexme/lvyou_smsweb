# 设备协议与假设备规格（阶段 0 / B 路）

> 依据：原版仓库 `~/workspace/projects/lvyou_smsweb`（HEAD `8fb613d`，只读静态提取）与
> `~/workspace/goals/lvyou-smsweb-optimization/files/lvyou_smsweb-multi-agent-review-rust-2026-12-14.md`。
> **未连真实设备。** 本文所有设备侧行为（固件如何响应、字段真实类型、成功报文长相）均为
> **静态推断**，标注为「推断/待真机」；只有「原版代码发了什么、怎么判定」是代码事实，附 `文件:行号`。
> 原则：原版一致优先，线协议逐字复刻；唯一有意偏离是成功判定——失败/未知不得报成功
> （原版多处只看 HTTP 200 的假成功点在 §3 逐个标出，Rust 版按 §5.4 收紧，需阶段 0 拍板确认）。
> 本文不引用任何 AI 生成文档，不发明原版没有的设备功能。

计数口径：**设备端点 12 个**（按「方法 + 路径 + 动作参数」计，见 §3 总表；路径只有 5 条：
`/mgr`、`/ota`、`/ctrl`、`/ap`、`/saveForwardConfig`）。`httpx.DigestAuth` 调用点 13 处
（`device_client.py` 8 处 + `routes/devices.py` 5 处），`/ctrl` 是唯一不用 Digest 的端点（用 token）。

---

## 1. device_client 全细节

代码位置：`backend/device_client.py`（285 行，设备原语）、`backend/http_client.py`（共享客户端）、
`backend/security.py:141-173`（SSRF allowlist）、`backend/config.py:49-72`（超时/并发常量）。
注意：并非所有设备调用都在 device_client 里——短信、拨号、WiFi 下发、SIM、转发在
`backend/routes/devices.py` 里直连设备（见 §3 调用方列），Rust 版应全部收进一个 `DeviceClient`。

### 1.1 共享 HTTP 客户端

`backend/http_client.py:24-29`：进程级单例 `httpx.Client`，连接池
`max_connections=CONCURRENCY`（默认 64，`BMSCANCONCURRENCY`，`config.py:51`）、
`max_keepalive_connections=20`、**`follow_redirects=False`**（SSRF 安全，设备返回 3xx 即当普通响应处理，
多数调用方判非 200 即失败）、默认超时 `TIMEOUT`（见 §1.4）。
无自定义 User-Agent / 请求头（httpx 默认 UA，推断）；无 TLS（全程明文 `http://`，协议所限）。
Rust 对应：`reqwest::Client::builder().redirect(Policy::none()).pool_max_idle_per_host(..)`，
且不要给设备请求加原版没有的头（固件对未知头的容忍度待真机，见 §6）。

### 1.2 Base URL 构造（含 IPv6 问题）

全部 14 处 URL 构造都是字符串拼接 `f"http://{ip}/<path>"`
（`device_client.py:48,81,103,126,150,171,235,275`；`routes/devices.py:403,450,487,545,594,650`）：

- scheme 固定 `http`，无端口（默认 80），无路径前缀，`ip` 原样取自 DB `devices.ip` 或扫描结果，不做规范化。
- **IPv6 必坏**：不加方括号，`http://fd00::1/mgr` 会被解析成 host=`fd00`、port 非法或直接报错。
  而 allowlist 对 IPv6 是放行的（§1.5），DB `ip` 列宽 45 也容得下 v6——即「能入库、连不上」。
  扫描只支持 IPv4（`routes/scan.py:258-260`），所以 v6 设备只能靠其它途径入库。Rust 版必须用
  `device_base_url(ip: IpAddr) -> Url` 统一构造（v6 加 `[]`），这是对原版 bug 的修复而非协议变更；
  但设备固件是否监听 v6、Digest `uri` 里如何写，待真机（§6-V14）。
- 副作用：upsert 处理 DHCP 换 IP 时会把占用者改成 `__stale_<id>_<ts>`（`main.py:597`），
  这种行之后任何设备调用都会先被 allowlist 拒绝（非 IP 字面量），URL 拼接本身也无意义。
- 主机名一律拒绝：allowlist 用 `ip_address(ip)` 解析（`security.py:152`），域名过不了。

### 1.3 Digest 认证

原版代码对 Digest 的全部显式处理只有探测函数里三行，其余全部委托 `httpx.DigestAuth(user, pw)`：

**探测（识别设备）** `istargetdevice`（`device_client.py:46-72`）：

1. 先过 allowlist（抛 `HTTPException 400`，不在重试内）。
2. 无认证 `GET http://{ip}/mgr`。**期望恰好 401**，其它状态码（含 200）都抛 `RuntimeError` 进重试。
3. 检查响应头 `www-authenticate` 含子串 `Digest`（大小写敏感，`device_client.py:57`），
   用正则 `realm="([^"]+)"` 抽 realm（只认双引号形式，取第一个匹配，`:59-60`）。
4. **realm 必须等于 `asyncesp`**（`:62`），不等立即返回 `(False, realm)`，**不重试**——
   这是「是不是目标设备」的唯一指纹。
5. realm 对了，再发 `GET /mgr` 带 `httpx.DigestAuth(user, pw)`；200 → `(True, realm)`，
   否则抛错进重试。响应体不看。
6. 重试：`SCAN_RETRIES` 次（默认 3，`BMSCANRETRIES`，`config.py:55`），间隔
   `SCAN_RETRY_SLEEP_MS`（默认 300ms，`config.py:56`）。**密码错误（认证后仍 401）也重试满 3 次**，
   每次都重走「无认证探测 + Digest 流程」。最终返回 `(False, last_realm)`；
   从未拿到 realm 时 `last_realm=None`。

**其余 12 处 DigestAuth 调用**（§3 表中标 Digest 的端点）：代码只传用户名/密码，
**不指定 algorithm、qop、nonce、cnonce、nc、opaque、stale、charset、userhash 中任何一项**——
全部由 httpx 按设备 challenge 决定。由此静态推断（httpx `DigestAuth` 的标准 auth-flow 行为，
版本未锁定 `httpx>=0.25.0`，`backend/requirements.txt:3`，具体细节随版本可能变）：

- 每次逻辑调用先发一个**无 Authorization 头**的请求，收到 401 + `WWW-Authenticate: Digest ...`
  后计算 response 再重发一次。即每个端点实际打设备 2 次 HTTP 请求；`istargetdevice` 成功路径是
  3 次（手工探测 1 次 + DigestAuth 流程 2 次）。固件必须保证无认证的那次不执行副作用
  （尤其 `GET /mgr?a=sendsms`、`/ota?a=updOtaOnline`），**待真机验证（§6-V2）**。
- 每次调用都新建 `DigestAuth` 对象，**不跨请求缓存 nonce**，nc 大概率每次从 1 开始（推断）。
  Rust 版照此做最安全：每逻辑请求独立 challenge-response，不做 preemptive auth、不复用 nonce。
- algorithm/qop 的实际取值取决于固件 challenge：固件给 `algorithm=MD5` 还是缺省、
  给不给 `qop="auth"`、nonce 长什么样、是否带 `opaque`/`stale`，代码里**无任何证据**。
  httpx 支持的算法集合与固件的偏差（qop 缺失、uri 含 query 的算法、MD5-sess 等）是最大协议风险，
  必须抓包（§6-V1）。Rust 自研实现按 RFC 7616 做全，见 §7.1。
- 用户名/密码来源：DB `devices.user/passwd`，空则回落硬编码 `admin`/`admin`
  （`config.py:23-24`，`DEFAULTUSER/DEFAULTPASS`；注意 `BMDEVUSER/BMDEVPASS` 环境变量后端从不读，
  报告 P1-3）。多数调用点 `.strip()` 后使用（如 `devices.py:396-397`、`main.py:544-545`），
  即密码首尾空格会被吃掉——复刻时注意，这是既有行为。

### 1.4 超时

`TIMEOUT = float(BMHTTPTIMEOUT, 默认 5.0)` 秒（`config.py:50`），是共享客户端默认超时
（httpx 中该值同时作用于 connect/read/write/pool 各阶段，推断）。各端点覆盖值见 §3 表，
规律：读 `TIMEOUT` 或 `+5`，写配置 `+10`，拨号 `int(TIMEOUT)+8`（注意取整，`devices.py:439,450`），
短信 `+3`。无总时长上限、无重试（探测除外）；批量靠共享线程池并发（`http_client.py:44`，
`max(CONCURRENCY,32)` 线程），单台最慢决定整批耗时。Rust 版逐端点复刻超时分档；
reqwest 的 `timeout` 是整请求总超时，与 httpx 分阶段语义不同，数值照搬但语义差异要记账（§7.1）。

### 1.5 SSRF allowlist

`ensure_device_ip_allowed`（`device_client.py:39-42`）→ `is_device_ip_allowed`（`security.py:141-173`），
不通过抛 `HTTPException(400, "设备 IP 不在允许的内网范围内")`。规则：

- 必须是 IP 字面量（域名拒绝）；回环、链路本地、组播、未指定、保留地址一律拒绝（v4/v6 同）。
- IPv4：必须 `is_private`，且必须落在**本机网卡直连网段**内（`ip -o -4 addr show` 枚举，
  排除 lo，缓存 60s `BMLOCALNETSCACHETTL`，`security.py:105-138`）。
  **fail-open**：枚举不到任何本机网段时只查 `is_private` 就放行（`security.py:161-163`）。
- IPv6：只查 `is_private or is_site_local`，**无本机网段第二层**——与 §1.2 的 URL bug 叠加，
  v6 是「白名单更宽、实际连不上」。
- 覆盖面：device_client 每个函数入口都查；`routes/devices.py` 直连处也查
  （`:395,437,482,511,543,589,618`）。两个例外要记账：
  ① `ensure_device_token` 缓存命中时在 allowlist 之前就返回 token（`device_client.py:251-256`），
  靠拨号路由先查（`devices.py:437`）兜底；② **扫描的 ping 预热与 TCP80 探测不走 allowlist**
  （§4），任意 CIDR 先扫一遍，Digest 验证阶段才被 allowlist 挡。
- 调用方对 allowlist 异常的处理不一致：有的转成 `ok:false` 结果（WiFi/SIM/转发/OTA 任务），
  有的直接上抛成 HTTP 400（短信 `devices.py:395` 在 try 外、拨号 `:437`、单台 SIM `:589`），
  详情页 `getdevicedata` 的 allowlist 异常也上抛（`device_client.py:76` 在 try 外）。
  Rust 版保留「拒绝且不发请求」的语义即可，错误映射按 API 契约（A 路）定。

### 1.6 拨号 token：获取 / 缓存 / 失效（永不刷新）

- 获取 `fetch_device_token`（`device_client.py:271-285`）：`POST /mgr?a=getHtmlData_passwdMgr`，
  Digest 认证，body 是**硬编码百分号编码**字节串 `keys=%7B%22keys%22%3A%5B%22TOKEN%22%5D%7D`
  （即 `keys={"keys":["TOKEN"]}` 编码后，`:273`）——与其它 keys 请求的手拼未编码 body 不同（§2），
  复刻时逐字照抄最稳。`raise_for_status()` 后取 JSON `data.TOKEN`，**不查 `success` 字段**，
  用正则 `<[^>]+>` 剥掉所有 HTML 标签再 `.strip()`（`:285`）——推断固件返回的 TOKEN 里混有
  HTML（如 `<span>...</span>` 包裹），真实形态待真机（§6-V6）。`payload` 不是 dict 时 `.get` 直接抛错。
- 缓存 `ensure_device_token`（`:250-268`）：DB `devices.token`（明文 Text 列，`db.py:84`）
  非空就**直接用，永不验证、永不刷新、永不失效**。缓存未命中才走
  allowlist → `istargetdevice` 探测（失败抛 400 `Device authentication failed`）→
  `fetch_device_token`（空 token 抛 400 `Failed to fetch token`）→ 写 DB（写失败吞掉，
  本次仍返回 token，下次重新抓）。
- **失效问题**：设备改密码、token 轮换、设备换 IP 后，旧 token 永远留在 DB；
  拨号 `/ctrl` 失败（`devices.py:458`）不回清缓存、不重试抓取——改过密的设备拨号永久失败，
  只能手动清 DB。且 `ensure_device_token` 在拨号路由 try 之外（`devices.py:438`），
  抓 token 抛错直达 HTTP 400/500 而非 `ok:false`。Rust 版目标行为：`/ctrl` 返回认证类失败时
  清缓存、重抓 token、重试一次（§5.4 场景 T-14），这是修 bug 的有意偏离，需拍板。
- token 走 GET query 明文传输（`devices.py:441`），会进设备/中间日志；协议所限，复刻但不额外落日志。

---

## 2. 编码怪癖（复刻红线）

设备请求有四种编码方式，混用，**不能统一成 reqwest `.form()` / `.query()` 就完事**，
固件对每种的解析宽容度未知（待真机 §6-V5）：

| # | 方式 | 用在 | 细节 |
|---|---|---|---|
| E1 | 手拼未编码 body | `getHtmlData_index`、`getHtmlData_propfMgr`（`device_client.py:78,100,123`） | body = `keys=` + `json.dumps({"keys":[...]})` 原文，含 `{}`、`"`、`[]` 和 json 默认分隔符空格，**不做百分号编码**，但 Content-Type 声明 `application/x-www-form-urlencoded`。例：`keys={"keys": ["DEV_ID", ...]}` |
| E2 | 硬编码百分号编码 body | token 抓取（`device_client.py:273`） | `keys=%7B%22keys%22%3A%5B%22TOKEN%22%5D%7D`，与 E1 语义同构但编码相反 |
| E3 | `data=` dict 表单 | `updateProf`、`updatePhnum`、`saveForwardConfig` | httpx 做标准 form urlencoding（推断：`quote_plus` 风格，空格 `+`）。配置全文 `propf`、转发密钥都走这里 |
| E4 | `params=` query | 所有带 `a=`/`cmd=` 的请求 | httpx 做 query urlencoding（推断）。短信内容、TTS 文本、WiFi ssid/pwd、token 都在 query 里明文 |

Rust 版：E1/E2 用原始字节 body 逐字构造；E3/E4 用 `form_urlencoded` 序列化，
但空格编码（`+` vs `%20`）、非 ASCII（中文短信/TTS/SSID）的编码字节必须与 httpx 对齐并经 mock 断言
（§5.3 请求录制），最终以真机抓包为准（§6-V5）。

响应解析的共同模式：`resp.json()` 后判 `isinstance(dict) and data.get("success") and isinstance(data.get("data"), dict)`
（`device_client.py:90,111,136`）——`success` 是**真值判断**（`1`/`"true"` 也算过）；
短信更严，要求 `success is True`（`devices.py:411`）；拨号看 `code == 0` 且缺失默认 0（`devices.py:455`）；
token/OTA 不查业务字段。响应体大小无上限、Content-Type 不校验（`resp.json()` 只看内容，推断）。

---

## 3. 设备端点全表（12 个）

超时列为默认值（`TIMEOUT=5s` 时的实际秒数）。「假成功」= 原版只看 HTTP 200（或等价宽松判定），
设备业务失败也会报成功。调用方行号为发起设备请求的代码位置。

| # | 端点 | 认证 | 超时 | 参数编码 | 业务成功判定（原版） | 调用方 |
|---|---|---|---|---|---|---|
| D1 | `GET /mgr`（无参数，探测） | 先无认证，后 Digest | 5s/次，×3 重试 | — | 首响应 401+Digest+realm=`asyncesp`，且 Digest 后 200 | `device_client.py:53,64` |
| D2 | `POST /mgr?a=getHtmlData_index` | Digest | 5s | E1 keys body | 200 + `success` 真值 + `data` 为 dict | `device_client.py:80-86`（全量）、`:102-108`（WiFi 子集） |
| D3 | `POST /mgr?a=getHtmlData_propfMgr` | Digest | 10s | E1 keys body | 同 D2，取 `data.PROPF` | `device_client.py:125-132` |
| D4 | `POST /mgr?a=updateProf` | Digest | 15s | E3 form | **只看 200（假成功）** | `device_client.py:149-160` |
| D5 | `POST /mgr?a=getHtmlData_passwdMgr` | Digest | 10s | E2 硬编码 body | 非 2xx 抛错；取 `data.TOKEN` 剥 HTML 后非空（不查 success） | `device_client.py:274-281` |
| D6 | `GET /mgr?a=sendsms` | Digest | 8s | E4 query | 200 + JSON `success is True`（严格） | `routes/devices.py:402-407` |
| D7 | `GET /ctrl?cmd=teldial&token=...` | **token（无 Digest）** | 13s | E4 query | 200 + `code==0`，**code 缺失默认 0（假成功面）** | `routes/devices.py:450` |
| D8 | `GET /ap?a=apadd` | Digest | 10s | E4 query | **只看 200（假成功）** | `routes/devices.py:486-491` |
| D9 | `POST /mgr?a=updatePhnum` | Digest | 10s | E3 form | **只看 200（假成功）**，且立即回写 DB | `routes/devices.py:544-550`（批量）、`:593-599`（单台） |
| D10 | `POST /saveForwardConfig` | Digest | 10s | E3 form | **只看 200（假成功）** | `routes/devices.py:649-652` |
| D11 | `GET /ota?a=chkNewVer` | Digest | 5s | E4 query | 非 2xx 抛错；空体/非 dict 当 `{}`，**`ok:True` 照报（假成功面）** | `device_client.py:170-175` |
| D12 | `GET /ota?a=updOtaOnline` | Digest | 5s | E4 query | **只看 200（假成功）**，不读响应体 | `device_client.py:234-239` |

### D1 探测 / 扫描验证 — `GET /mgr`

见 §1.3。调用方：扫描验证 `routes/scan.py:192`；短信前置 `routes/devices.py:399`；
WiFi 下发前置 `:483`；转发前置 `:619`；token 抓取前置 `device_client.py:257`。
注意不一致：SIM（D9）、配置读/写（D3/D4）、OTA（D11/D12）、详情（D2）**不做前置探测**，
直接 Digest 请求。带前置探测的操作单台实际请求数 = 探测 3 次 + 业务 2 次（推断，§1.3）。

### D2 设备详情 / 状态 — `POST /mgr?a=getHtmlData_index`

- 请求 keys（全量版 `device_client.py:77`）：`DEV_ID, DEV_VER, SIM1_PHNUM, SIM2_PHNUM,
  SIM1_OP, SIM2_OP, SIM1_STA, SIM2_STA, SIM1_SIGNAL, SIM2_SIGNAL, WIFI_NAME, WIFI_DBM`。
  WiFi 子集版（`:99`）只请求 `WIFI_NAME, WIFI_DBM`，同一端点。
- 响应：`{"success": <真值>, "data": {...}}`（结构为代码假设，待真机）。失败/异常一律吞掉返回
  `None`（全量）或 `{"wifiName":"","wifiDbm":""}`（子集）——**「设备离线」与「WiFi 名为空」不可区分**。
- 字段消费方式（类型假设，全部待真机 §6-V4）：
  - upsert（`main.py:573-581`）：`DEV_ID/DEV_VER/SIMx_PHNUM/SIMx_OP/SIMx_STA` 按字符串 `.strip()`，
    非字符串（如数字型 DEV_ID）直接抛错使该台保存失败；`SIMx_SIGNAL` 用 `int(...)` 强转，
    `"-70dBm"` 这类带单位值会抛错；`SIMx_OP` 为空时回落 `SIMx_STA` 原文（`_bm_op_from_sta` 只是 strip，
    `main.py:534-535`，无运营商映射表）。
  - 详情页（`routes/devices.py:326-329`）：实时拉 D2 但只取 `WIFI_NAME/WIFI_DBM` 覆盖返回，
    SIM/信号仍是 DB 旧值且不回写；`forwardconfig:{}`、`wifilist:[]` 硬编码 stub。
  - WiFi 预览（`routes/devices.py:508-519`）：取子集版 `wifiName`，失败显示 `(未知)`。
- `WIFI_DBM` / `SIMx_SIGNAL` 的真实单位与符号（负 dBm 还是百分比）代码无证据，待真机。

### D3 批量配置读 — `POST /mgr?a=getHtmlData_propfMgr`

请求 keys 只有 `PROPF_1_1_1`（`device_client.py:123`），响应却取 `data.PROPF`（`:137`）——
**请求键与响应键不对称**，复刻时照抄，真实键名待真机（§6-V7）。`PROPF` 为字符串直接返回；
非字符串则 `json.dumps` 成字符串（`:138-140`）；缺失返回空串 `""`（不是 None，上层当读成功）。
配置文本结构（上层假设，`routes/config.py:105-131`）：开头主配置 JSON + 分隔符 `~~--==~~--==`
+ 消息模板段；主 JSON 必须含 `wps`、`uip` 键才算有效。含密钥全文会返回浏览器（报告已记）。
调用方：`routes/config.py:226`（读/预览/写前读/写后回读共用）。

### D4 批量配置写 — `POST /mgr?a=updateProf`

form 字段（`device_client.py:152-157`）：`hiddenWifi=1`、`hiddenAdminPwd=1`、`hiddenUserPwd=1`、
`propf=<配置全文>`。三个 hidden 字段语义为推断（大概是「不改 WiFi/管理员密码/用户密码」的标志），
待真机（§6-V7）。**只看 200**；上层写后回读（D3）只做结构校验
（主 JSON 有效、分隔符在、关键键在，`routes/config.py:282-290,306-314`），
**不与写入内容做相等比较**——设备忽略写入、回读到旧配置也判 `ok:True, changed:True`（假成功）。
校验失败尝试回滚写原配置，但**回滚结果不检查**（`config.py:287,311`）。
正则预览/写入/预设模板（`clean_message_templates`，`config.py:134-218,253-266,293-314`）
都是本地变换，不产生额外设备端点。

### D5 token 抓取 — `POST /mgr?a=getHtmlData_passwdMgr`

见 §1.6。唯一调用链：拨号缓存未命中时经 `ensure_device_token` 调用。

### D6 短信 — `GET /mgr?a=sendsms&sid=&phone=&content=`

- 前置：slot∈{1,2}、手机号正则 `^\+?[0-9]{5,15}$`（`main.py:137`）、内容非空且 ≤500 字
  （`SMS_MAX_LEN`，`config.py:68`）、限流、allowlist、D1 探测（`routes/devices.py:381-401`）。
- query 参数：`a=sendsms`、`sid=<slot 字符串>`、`phone`、`content`（E4 编码，内容明文进 query）。
- 判定是全表最严的：200 且 JSON `success is True` 才 `ok:True`；200 但 success 非 True →
  `ok:False "设备返回发送失败"`；200 非 JSON → `ok:False "设备返回异常"`；非 200 → `ok:False` 带状态码；
  异常 → `ok:False`（`:408-422`）。**但 HTTP 层一律 200 返回前端**，前端不查 `ok` 即假成功（报告 P0-8，
  属 API/前端契约，A 路处理；设备层判定本身正确，Rust 版保留并把失败如实上抛）。
- 无幂等键：超时后用户重试可能重复发送，设备侧是否去重未知（§6-V8）。

### D7 拨号 / TTS — `GET /ctrl?token=&cmd=teldial&p1..p7`

- 无 Digest，靠 query 里 `token`（D5 抓取、DB 缓存，§1.6）。前置：slot/手机号校验、限流、
  allowlist、`ensure_device_token`（在 try 外，抛错直达 400/500，`routes/devices.py:425-438`）。
- 参数（`:440-448`）：`p1=slot`、`p2=phone`、`p3=duration`（下限 10，默认 175，无上限）、
  `p4=tts 文本`（strip 后，可空）、`p5=tts_times`（下限 0，默认 2）、`p6=tts_pause`（下限 0，默认 1）、
  `p7=after_action`（默认 1）。各 p 的设备侧语义为推断，待真机（§6-V9）。
- 判定：200 且 `payload.code == 0`（`:455`）。**假成功面**：响应非 JSON 时 payload=
  `{"raw": text}`，无 `code` 键 → 默认 0 → 判成功；`code:false` 在 Python 里 `==0` 也判成功；
  `code:"0"`（字符串）反而判失败。失败统一 `ok:False "设备返回拨号失败"`，不带设备错误详情，
  不清 token 缓存（§1.6）。成功时把设备 payload 原样透传前端 `resp`（`:457`）。

### D8 WiFi 下发 — `GET /ap?a=apadd&ssid=&pwd=`

前置 D1 探测；ssid/pwd 无长度/字符校验，直接进 query（`routes/devices.py:477-497`）。
**只看 200**，响应体不读。设备是「新增 AP 配置」还是「切换 WiFi」、下发后是否重启/断网、
旧 ssid 是否保留，代码无证据（§6-V10）。批量入口 `:526-535`，预览走 D2 子集（`:500-523`）。

### D9 SIM 号码写 — `POST /mgr?a=updatePhnum`

form：`sim1Phnum`、`sim2Phnum`（可空串，号码不校验）。批量（`routes/devices.py:538-577`）
与单台（`:583-610`）同一端点；都不做 D1 前置探测。**只看 200**，且 200 即回写 DB
`sim1number/sim2number`（批量 `:568-576`、单台 `:600-604`）——设备业务失败时 DB 与设备不一致。
单台失败返回 HTTP 200 + `ok:False`（前端假成功面同 D6）。

### D10 转发 / 增强转发 — `POST /saveForwardConfig`

前置 D1 探测。form 恒含 `method=<forward_method>`，其余字段按 method 分发
（`routes/devices.py:613-658`，模型字段 `:207-239`）：

| method | 附加 form 字段 |
|---|---|
| `0` | 无（推断：关闭转发） |
| `1`、`2` | `BARK_DEVICE_KEY0/1/2` |
| `8` | `SMTP_PROVIDER/SERVER/PORT/ACCOUNT/PASSWORD/FROM_EMAIL/TO_EMAIL/ENCRYPTION` |
| `10`、`11`、`16` | `WDF_CWH_URL1/2/3` |
| `13` | `WDF_CWH_URL1/2/3` + `WDF_SIGN_KEY1/2/3` |
| `21` | `SCT_SEND_KEY` |
| `22` | `SC3_URL` |
| `30` | `PPToken/PPChannel/PPWebhook/PPFriends/PPGroupId` |
| `35` | `WPappToken/WPUID/WPTopicId` |
| `90` | `LYWEB_API_URL` |
| 其它（含基础转发 `99`，`config.py:72`） | `forwardUrl`、`notifyUrl` |

method/URL/密钥均不校验，密钥明文 HTTP 下发（协议所限）。**只看 200**（附带回 `status`）。
基础转发入口（`:671-683`）是把 `method=99` 塞进增强模型复用同一任务函数。
各 method 的设备侧含义、未知 method 设备如何反应，待真机（§6-V11）。无前端调用方（报告 §1.1）。

### D11 OTA 检查 — `GET /ota?a=chkNewVer`

`raise_for_status()` 后解析 JSON；空体→`{}`，非 dict→`{}`（`device_client.py:176-178`）；
非 JSON 且非空则抛错。消费（`:196-208`）：`curVer` 非空即写 DB `firmware_version`；
`hasUpdate = bool(data.hasUpdate) or (newVer 非空 and newVer != curVer)`——字符串不等判更新，
降级/格式差异也会报有更新。**假成功面**：设备回 200 空体/缺字段时仍 `ok:True, hasUpdate:False`，
与「已是最新」不可区分。字段名/类型（`curVer/newVer/hasUpdate`）为代码假设，待真机（§6-V12）。

### D12 OTA 升级 — `GET /ota?a=updOtaOnline`

先重跑 D11：`newVer` 为空或等于 `curVer` 直接 `ok:False "已是最新版本"`（不发升级请求）；
否则发 D12，**只看 200**，不读体、不轮询进度/结果（`device_client.py:223-240`）。
设备升级中重启导致连接断开/超时会被报失败（实际可能已升级），反之 200 也不代表升级成功。
无互斥：同台设备并发升级不拦截（仅有 IP 维度限流，`routes/devices.py:688-695`）。

---

## 4. 扫描协议

入口 `POST /api/scan/start`（`routes/scan.py:273-278`）：`cidr` 可空（自动猜）、`group`、
`user/password`（空则回落 `admin/admin`）。状态经 `GET /api/scan/status/{scan_id}` 轮询
（`:281-288`），状态存进程内存字典（`:126-127`，双进程下 v4 发起 v6 查不到，报告 §5.2）。
无取消、无并发上限、无限流。

流程（`_scan_worker` `:153-208` + `_run_scan_bg` `:211-251`）：

1. **网段解析**：`cidr` 为空时 `guess_ipv4_cidr`（`security.py:59-96`：默认路由接口网段 →
   任一非 lo 接口网段 → 兜底 `192.168.1.0/24`）。非 IPv4 直接 400（`scan.py:258-262`）。
   **不校验 CIDR 私有性/与本机网段关系**——任意网段都能扫（报告 P1-2）。
2. **ping 预热** `prewarm_neighbors`（`security.py:206-241`）：对网段前
   `CIDRFALLBACKLIMIT`（默认 1024，`config.py:54`）个主机并发 `ping -c 1 -W 1`，
   8 秒截止，共享线程池执行，完后 `sleep 0.2`。目的：填 ARP 表。**不走 allowlist**。
   （`PREWARM_CONCURRENCY=64`、`TCP_CONCURRENCY=128` 是死配置，实际都挤共享池，报告 §4。）
3. **ARP 表** `get_arp_table`（`security.py:176-202`）：读 `/proc/net/arp` + `ip neigh show`，
   取 IP→MAC（大写，过滤全零 MAC）。候选 IP = ARP 表中落在网段内的 IP 优先，
   再补网段主机序，**总上限 1024**（`scan.py:162-171`）——大网段（/16）只扫前 1024 个，
   ARP 优先保证已知设备不被截断，但顺序依赖 ARP 表迭代序。
4. **TCP80 探测** `tcp_port_open`（`security.py:255-260`）：`socket.create_connection(ip, 80)`，
   超时 `TCP_TIMEOUT` 默认 0.3s（`config.py:53`），共享池并发。**不走 allowlist**。
   进度计数 `scanned` 被设为「80 开放数量」而非已扫数量（`scan.py:184`），误导前端进度。
5. **Digest 验证**：对每个 80 开放 IP 并发跑 D1 `istargetdevice(ip, user, password)`
   （`scan.py:190-200`），用**请求传入的凭据**。allowlist 拒绝（`HTTPException`）静默跳过；
   realm 不符/认证失败也跳过。命中记 `{ip, mac(ARP), devId:"", grp}`。
   注意状态机：worker 结束先置 `done`（`:208`），随后保存阶段改 `saving` 再置 `done/error`
   （`:224-244`），轮询方可能在保存前看到 `done` 拿到未落库结果。
6. **upsert 落库** `upsertdevice`（`main.py:572-640`）：逐台串行。先用传入的 user/pw 调 D2 拉详情，
   按 `devId` → `mac` → `ip` 顺序匹配已有行（`:585-590`）；DHCP 换 IP 时把占用目标 IP 的行
   改成 `__stale_...` 释放唯一约束（`:592-602`）；更新/新建行，`status="online"`、
   `lastSeen=now`，SIM 字段用 D2 结果**整体覆盖**（D2 失败返回 `{}` 时 SIM 被清成空串，`:614-619`）。
   D2 字段类型异常（§3-D2）在 commit 的 try 之外抛错，由保存循环逐台捕获记 failed（`scan.py:236-238`）。

**凭据落库 bug（必须修、非复刻）**：探测用请求传入的 `user/password`（`scan.py:192,275-276`），
落库却写死 `DEFAULTUSER/DEFAULTPASS`（`scan.py:231`）。后果叠加：upsert 内部 D2 也用默认凭据
（改过密的设备拉不到详情，SIM 被清、devId 为空靠 mac/ip 匹配），且已有行的 `user/passwd`
被默认凭据**覆盖**（`main.py:610-611`）——扫一遍，改过密码的设备全部失联。
Rust 版：透传实际探测凭据落库，且不以默认凭据覆盖已有非默认凭据；`devices.token` 在凭据/IP
变更时应清掉（原版不清，与 §1.6 叠加）。

---

## 5. 假设备（mock）规格

目标：无真机时让 Rust 版设备层可测、可回归；真机样本回来后 mock 按样本校准。
mock 是**测试替身**，不是新功能；其响应形态在真机校准前只是「与原版代码假设一致」的形态。

### 5.1 最小端点清单

一个 mock 实例 = 一台假设备，监听一个 `ip:port`（端口可配，见 §5.5 的 allowlist 问题），
实现 §3 全部 12 个端点（5 条路径）：

| 路径 | 动作分发 | 必须行为 |
|---|---|---|
| `GET /mgr` | 无 `a` → D1 探测 | 无/错 Authorization → 401 + `WWW-Authenticate: Digest realm="asyncesp", nonce=..., qop=..., algorithm=...`（可配）；正确 → 200（体可配，默认空/HTML） |
| `GET /mgr?a=sendsms` | D6 | Digest 校验后按编程响应；记录短信（slot/phone/content）供断言 |
| `POST /mgr?a=getHtmlData_index` | D2 | 解析 E1 keys body，返回 `{"success":true,"data":{...}}`，只回请求的 keys（或全回，可配） |
| `POST /mgr?a=getHtmlData_propfMgr` | D3 | 返回 `{"success":true,"data":{"PROPF":"<当前配置>"}}` |
| `POST /mgr?a=updateProf` | D4 | 校验 hidden 字段存在，`propf` 存入状态；按编程响应 |
| `POST /mgr?a=getHtmlData_passwdMgr` | D5 | 返回 `{"success":true,"data":{"TOKEN":"<可配形态，含 HTML 包裹模式>"}}` |
| `POST /mgr?a=updatePhnum` | D9 | `sim1Phnum/sim2Phnum` 存入状态 |
| `GET /ap?a=apadd` | D8 | `ssid/pwd` 存入状态（当前 WiFi 随之变，D2 子集可读回） |
| `POST /saveForwardConfig` | D10 | 整表 form 存入状态供断言 |
| `GET /ota?a=chkNewVer` | D11 | 返回 `{"curVer":..., "newVer":..., "hasUpdate":...}`（可配） |
| `GET /ota?a=updOtaOnline` | D12 | 记录升级请求；可编程为成功/重启断连/超时 |
| `GET /ctrl?cmd=teldial` | D7 | 校验 `token` 与状态一致，否则业务失败；记录 p1-p7 |

未知路径/未知 `a`：默认 404（可配），用于测 Rust 版不把未知响应当成功。
所有 Digest 端点共用同一套服务端 Digest 校验（§5.2），`/ctrl` 只认 token。

### 5.2 Digest 服务端行为（可编程）

- 凭据：`user/password` 可配（默认 `admin/admin`）；realm 默认 `asyncesp`，可改（测 D1 指纹拒绝）。
- challenge 可配维度：`algorithm`（缺省 / `MD5` / `MD5-sess` / `SHA-256`）、
  `qop`（缺省 / `"auth"` / `"auth,auth-int"`）、`nonce`（固定值/每次随机/过期后 `stale=true` 重发）、
  `opaque`（有/无）、header 格式（引号/空格/参数序，测解析器宽容度）。
- 校验：按 RFC 7616 重算 response 比对；**记录每次请求的 Authorization 头原文与 uri**
  （断言 Rust 版 uri 是否含 query、nc 递增、cnonce 存在、opaque 回显）。
- 故障模式：永远 401（密码对也 401）、首请求 200 不发 challenge（测 D1 拒绝）、
  challenge 无 Digest（Basic）、realm 大小写变体、nonce 用一次即失效（测 stale 重试上限）。

### 5.3 可编程响应（每端点独立）

每个端点挂一个响应程序（队列或常驻），至少支持以下模式，模式可按「第 N 次请求」编排：

| 模式 | 形态 | 测什么 |
|---|---|---|
| 成功 | 该端点标准成功体（§5.1） | 正常路径、状态回读 |
| 业务失败 | 200 + `{"success":false,...}` / D7 `{"code":非0}` / 200 + 纯文本错误 | **不假成功**（核心） |
| 认证失败 | 401 + challenge（错密码/过期 nonce/stale） | Digest 重试与上限、错误分类 |
| HTTP 错误 | 400/403/404/500、302 重定向（带 Location 指向外网地址） | 不跟随重定向、错误分类 |
| 超时/慢 | 延迟 > 客户端超时、延迟后成功、连接后不发数据 | 超时分档、不自动重试非幂等操作 |
| 畸形 | 非 JSON、截断 JSON、JSON 数组、字段类型错（数字型 DEV_ID、`"-70dBm"`、TOKEN 为数字/含标签）、空体、超大体 | 解析健壮性、未知≠成功 |
| 断连 | accept 后立即关闭、响应一半关闭、D12 后模拟重启（一段时间内拒连） | 错误分类、OTA 未知状态 |

同时 mock 必须**录制请求**：方法、原始 path+query、原始 body 字节、Content-Type、Authorization 头，
供断言 E1-E4 编码逐字一致（§2）、无认证首请求不产生副作用（mock 侧未认证请求不得改状态，
且测试断言 Rust 版没有在 401 后重复执行业务动作两次）。

### 5.4 状态模型

```text
MockDevice {
  credentials: { user, password, realm="asyncesp" },
  digest:      { algorithm, qop, nonce_policy, opaque },
  token:       String,            // D5 返回值形态可配：纯文本 / HTML 包裹
  config:      String,            // PROPF 全文，D4 写、D3 读；初始给一份含 wps/uip + 分隔符的样本
  sim:         { sim1_phnum, sim2_phnum, sim1_op, sim2_op, sim1_sta, sim2_sta,
                 sim1_signal, sim2_signal },   // D2 读、D9 写 phnum
  wifi:        { name, dbm },     // D2 读、D8 写 name
  dev:         { dev_id, dev_ver },
  ota:         { cur_ver, new_ver, has_update, upgrade_behavior },
  forward:     Option<FormMap>,   // D10 最近一次写入
  sms_log:     Vec<{slot, phone, content}>,
  dial_log:    Vec<{p1..p7}>,
  faults:      Map<Endpoint, ResponseProgram>,
  requests:    Vec<RecordedRequest>,
}
```

多实例：扫描测试需要同网段多台（不同 IP/端口、不同 realm/凭据/故障）+ 非设备主机
（80 开放但 realm 不符、80 开放回 200、80 关闭）。mock 应支持一进程多实例或多端口模拟。

### 5.5 与 allowlist 的冲突（设计要点）

原版 allowlist 拒绝回环地址（`security.py:156`），mock 跑在 `127.0.0.1` 会被 Rust 版
（若照抄 allowlist）直接拒绝，根本发不出请求。解法三选一，推荐 (a)：

- (a) `DeviceClient` 构造时注入 `Allowlist` 策略与 base-url 解析器，生产默认严格策略，
  测试注入「允许 127.0.0.1:port」的策略——**仅测试构建/显式配置可开，生产路径不可达**；
- (b) mock 绑本机局域网 IP（落在直连网段内），端口仍需可配（原版 URL 无端口，Rust 版
  `device_base_url` 需支持测试端口覆盖）；
- (c) 网络命名空间/veth 造假网段——最真实但最重，留给扫描集成测试。

### 5.6 测试场景表（场景 → 期望 Rust 版行为）

「期望」以「线协议复刻原版 + 失败不假成功」为准；与原版判定不同的行标 †（有意偏离，待拍板）。

| ID | 场景 | 期望 |
|---|---|---|
| T-01 | D1：realm=`asyncesp`、凭据正确 | 识别成功；请求序列为无认证→401→带 Digest→200（探测路径含手工首探） |
| T-02 | D1：realm 不符 / 首响应 200 / Basic challenge | 识别失败，不重试 realm 不符；不落库 |
| T-03 | D1：密码错误 | 重试满配置次数后失败；不无限重试；错误分类=认证失败 |
| T-04 | Digest：qop 缺省 / `auth` / algorithm 缺省 / MD5 / SHA-256 / 带 opaque | 均能完成认证；uri 含完整 query；opaque 原样回显 |
| T-05 | Digest：nonce 过期回 `stale=true` | 仅多重试一次；第二次仍 401 则失败 |
| T-06 | D2 成功 / success=false / 畸形 JSON / 数字型 DEV_ID / `"-70dBm"` | 成功正确映射；其余返回失败/未知，**不 panic、不清已有 SIM** † |
| T-07 | D6：success=true / false / 非 JSON 200 / 500 / 超时 | 仅 true 报成功；超时报未知（可能已发送），不自动重发 |
| T-08 | D7：code=0 / code≠0 / 非 JSON 200 / 无 code 字段 | 仅明确 code=0 报成功；非 JSON/缺 code 报未知 †（原版假成功） |
| T-09 | D8/D9/D10/D4：200 业务失败体 / 200 纯文本 / 500 | 业务失败与未知均不报成功 †；D9 失败不回写 DB † |
| T-10 | D3→改→D4→D3 回读：回读与写入不一致（mock 吞写） | 报失败/未知并尝试回滚，回滚结果也校验 †（原版只查结构） |
| T-11 | D11：有更新 / 无更新 / 空体 200 / 缺字段 | 前两类正确；空体/缺字段报未知而非「已最新」 † |
| T-12 | D12：200 / 超时断连（模拟重启）/ 500 | 200 仅报「已触发，未确认」或按真机样本判定 †；断连报未知，不报失败定论 |
| T-13 | D5：TOKEN 纯文本 / HTML 包裹 / 空 / success=false 但有 TOKEN | 剥标签后缓存；空 token 报错；success=false 不采信 †（原版采信） |
| T-14 | token 失效：D7 认证失败后 mock 换新 token | 清缓存→重抓→重试一次成功 †（原版永久失败）；仍失败则报错不循环 |
| T-15 | 编码断言：E1 body 逐字、E2 硬编码 body、E3/E4 中文与空格/特殊字符 | 与 §2 规格逐字节一致（录制请求比对） |
| T-16 | SSRF：目标为回环/公网/本机网段外私网/域名/302 跳外网 | 全部拒绝且不发请求（302 不跟随）；测试策略下仅放行 mock |
| T-17 | 扫描：混合网段（真设备/假 realm/80 关/ARP 有但无响应）+ 自定义凭据 | 只落库真设备；**落库凭据=探测凭据** †；scanned 计数语义正确 † |
| T-18 | 超时分档：各端点延迟跨档 | 在各自超时（§3 表）处失败，错误分类=超时；批量中单台超时不拖死整批 |
| T-19 | IPv6 mock（`[fd00::x]`） | 能连通（原版 bug 修复）；allowlist 第二层规则按拍板结果 |
| T-20 | 并发：批量 64 台 mock 混合成功/失败/超时 | 结果逐台对应、保序、部分失败如实报告，不整批假成功 |

---

## 6. 必须真机验证清单（18 项）

mock 只能验证「与代码假设一致」，下列每项的真实答案只在固件里；未验证前 Rust 版相应判定
只能标「未知」或按代码假设走并记风险。样本采集方式：对真机逐端点抓包（tcpdump/Wireshark
或中间代理录制原始请求/响应字节），脱敏后存为 mock 校准样本与回归金标准。

| ID | 验证项 | 为什么 mock 替代不了 | 需要的样本 |
|---|---|---|---|
| V1 | Digest challenge 全貌：algorithm、qop、nonce 格式/有效期、opaque、stale、header 格式 | 代码把一切委托 httpx，固件给什么完全未知；自研 Digest 写错一位就全灭 | D1 首响应 401 原始头 + httpx 成功请求的 Authorization 头（逐字段） |
| V2 | 无认证首请求是否执行副作用 | 每个 Digest 端点都先打一次无认证请求（§1.3）；若固件先执行后认证，短信/OTA 会双发 | 对 D6/D12 发无认证请求，观察设备是否真的发短信/升级 |
| V3 | Digest uri 计算口径：含 query 时 uri 写什么、POST 与 GET 是否一致 | 固件可能只认 path、或对 query 编码敏感，RFC 写法未必通 | 带 query 端点（D6/D8/D11）成功/失败各一组抓包 |
| V4 | D2 字段真实类型与取值：DEV_ID/信号/WIFI_DBM 是字符串还是数字、信号单位与符号、SIMx_STA 取值集、缺卡时字段形态 | upsert 的 `.strip()`/`int()` 假设一错就崩或清数据（§3-D2） | 双卡/单卡/无卡/无 WiFi 四种状态的 D2 完整响应 |
| V5 | E1-E4 编码宽容度：未编码 keys body、中文/空格/`+`/`&` 在 query 与 form 中的解析 | 固件的 form/query 解析器可能与 httpx 编码不对称，mock 按假设写无法证伪 | 中文短信、带空格 SSID、含 `&=` 的 TTS 各一次成功抓包 |
| V6 | D5 TOKEN 真实形态：HTML 包裹长相、token 长度/字符集、有效期、改密后是否轮换、`/ctrl` 认错 token 的响应 | 剥标签正则与永不刷新缓存都是猜测；失效判定（T-14）依赖错 token 的响应形态 | D5 原始响应、错 token 调 D7 的响应、改密前后 token 对比 |
| V7 | 配置读写：D3 响应键到底是 `PROPF` 还是 `PROPF_1_1_1`、PROPF 全文样本、D4 三个 hidden 字段语义、写失败的响应形态、写入是否需重启生效 | 键名不对称与 hidden 字段全是代码单方假设；写错配置可砖设备 | D3 完整响应、D4 成功/失败响应、改一处无害字段的回读对比 |
| V8 | D6 短信业务失败形态：success=false 时的完整体、无信号/欠费/卡槽空的响应、超时后短信是否已发 | 决定失败分类与「未知」边界；mock 编的失败体不代表固件 | 成功、卡槽空、无信号各一次 D6 响应 |
| V9 | D7 拨号参数语义：p3-p7 真实含义与取值范围、code 取值集、TTS 为空/超长行为 | p1-p7 映射全是推断；code 缺失假成功要靠真实成功体定判定 | 成功拨号请求/响应、参数越界响应、code 非 0 样本 |
| V10 | D8 WiFi 下发语义：apadd 是新增还是切换、下发后断网/重启时长、失败响应 | 影响批量下发的超时与成功判定；只看 200 无法区分 | 下发前后 D2 WiFi 字段、设备在线状态时间线 |
| V11 | D10 各 method 设备侧含义、未知 method 反应、保存失败响应、配置回读途径（有无） | 11 种 method 映射无任何设备侧证据；无回读则成功判定只能靠响应体 | 至少 method=0/99/一种 webhook 的成功与失败响应 |
| V12 | OTA：D11 字段名/类型/hasUpdate 真实形态、D12 响应体、升级时长、重启断连窗口、升级后 curVer 变化 | 字段全是代码假设；D12 只看 200 + 5s 超时与真实升级时长必然冲突 | D11 有/无更新响应、D12 全程抓包（含重启到恢复的时间线） |
| V13 | 设备并发与连接行为：同时多连接、keep-alive、慢响应、Digest nonce 并发复用 | 批量 64 并发打同一台/多台的真实表现决定连接池与并发上限 | 单台并发 8/32 请求的成功率与延迟 |
| V14 | IPv6：固件是否监听 v6、v6 下 Digest/realm 行为 | 决定 §1.2 修复是「修通」还是「明确不支持」 | v6 地址 D1 探测抓包（无 v6 环境则记为不支持并收紧 allowlist） |
| V15 | 固件版本差异：不同 DEV_VER 的 realm/端点/字段差异 | 单台样本可能不代表存量机群；realm 写死 `asyncesp` 是单点假设 | 至少两个固件版本的 D1+D2 样本 |
| V16 | 扫描真实网段行为：设备对 ping/TCP80 的响应、ARP 可见性、跨网段/隔离环境 | 扫描流水线每段都依赖局域网真实行为，mock 网段测不出 AP 隔离等问题 | 真实网段扫描一轮的 found/scanned 与已知设备清单对照 |
| V17 | 用户正则样本：存量用户实际用的 pattern/replacement/flags | 决定 §7.2 走拒绝策略还是必须上 fancy-regex；仓库里没有样本 | 向用户收集真实 pattern（尤其环视/反引/替换语法） |
| V18 | 长稳与异常恢复：设备挂死时 TCP 行为（拒连/黑洞/半开）、恢复后 nonce/token 是否失效 | 决定超时与错误分类是否够用 | 拔电/断网/恢复各一次的 D1/D2 表现记录 |

---

## 7. Rust 实现注意

### 7.1 reqwest + 自研 Digest 接口设计

reqwest 无内置 Digest（报告 §5.4）。建议接口（签名示意，非代码交付）：

```rust
pub struct DeviceClient {
    http: reqwest::Client,          // redirect: none, pool 上限对齐 CONCURRENCY
    allowlist: Arc<dyn Allowlist>,  // 生产严格策略；测试注入（§5.5）
    timeouts: TimeoutTable,         // §3 表分档，基数 TIMEOUT 可配
}
pub struct DeviceTarget { ip: IpAddr, user: String, password: String } // base_url 由 ip 构造，v6 加 []

impl DeviceClient {
    pub async fn probe(&self, t: &DeviceTarget) -> Result<ProbeOutcome, DeviceError>;        // D1
    pub async fn device_data(&self, t: &DeviceTarget) -> Result<DeviceData, DeviceError>;    // D2
    pub async fn wifi_info(&self, t: &DeviceTarget) -> Result<WifiInfo, DeviceError>;        // D2 子集
    pub async fn read_config(&self, t: &DeviceTarget) -> Result<String, DeviceError>;        // D3
    pub async fn write_config(&self, t: &DeviceTarget, propf: &str) -> Result<WriteOutcome, DeviceError>; // D4
    pub async fn fetch_token(&self, t: &DeviceTarget) -> Result<String, DeviceError>;        // D5
    pub async fn send_sms(&self, t: &DeviceTarget, slot: u8, phone: &str, content: &str) -> Result<(), DeviceError>; // D6
    pub async fn dial(&self, t: &DeviceTarget, token: &str, p: DialParams) -> Result<DialOutcome, DeviceError>;     // D7
    pub async fn wifi_apply(&self, t: &DeviceTarget, ssid: &str, pwd: &str) -> Result<WriteOutcome, DeviceError>;    // D8
    pub async fn sim_write(&self, t: &DeviceTarget, sim1: &str, sim2: &str) -> Result<WriteOutcome, DeviceError>;    // D9
    pub async fn forward_write(&self, t: &DeviceTarget, form: ForwardForm) -> Result<WriteOutcome, DeviceError>;    // D10
    pub async fn ota_check(&self, t: &DeviceTarget) -> Result<OtaInfo, DeviceError>;         // D11
    pub async fn ota_upgrade(&self, t: &DeviceTarget) -> Result<WriteOutcome, DeviceError>;  // D12
}

pub enum DeviceError {
    BlockedByAllowlist,                 // 不发请求
    AuthFailed,                         // 401 重试耗尽 / realm 不符（probe 区分 NotTargetDevice）
    NotTargetDevice { realm: Option<String> },
    BusinessFailed { detail: String },  // 200 但业务失败字段明确
    UnknownOutcome { detail: String },  // 200 但无法判定 / 超时后可能已执行 —— 绝不映射为成功
    Http { status: u16 },
    Timeout, Connect, MalformedResponse { detail: String },
}
```

Digest 层独立成小模块（可单测、可对 mock 与真机样本回归）：

- `parse_challenge(header) -> Challenge { realm, nonce, qop: Option<Vec<_>>, algorithm, opaque, stale }`：
  容忍参数序、空格、引号/无引号 token；多 challenge 头取 Digest 那个。
- `authorize(challenge, method, uri, user, password, body) -> String`（Authorization 头值）：
  algorithm 支持 MD5（缺省按 MD5）、MD5-sess、SHA-256、SHA-512-256（按 RFC 7616）；
  qop 优先选 `auth`，只有 `auth-int` 时需 body 哈希——body 必须可重放（见下）；
  无 qop 时走 RFC 2069 兼容公式；cnonce 用随机数生成，nc 从 `00000001` 起按 nonce 递增；
  opaque 原样回显；`uri` 用实际发送的 path+query（与 V3 样本校准）。
- 发送流程对齐原版：先无认证请求 → 401 带 Digest challenge → 带 Authorization 重发**一次**；
  `stale=true` 时允许再多一次；其余情况（第二次仍 401、非 Digest challenge）直接 `AuthFailed`，
  不循环。**不做 preemptive auth、不跨请求缓存 nonce**（对齐 httpx 每调用新建 DigestAuth 的行为，§1.3）。
- body 必须可重放：所有请求体先构造成 `Bytes` 再发送（E1/E2 原始字节、E3 form 序列化结果），
  401 重发用同一份字节；禁止流式 body。
- 非幂等操作（D6/D7/D12/D4/D8/D9/D10）**只允许 401 驱动的重发**，超时/断连不自动重试，
  返回 `UnknownOutcome` 交上层决定（防重复短信/重复升级）。
- 响应体设大小上限（原版无上限是缺陷；上限值按 D3 配置全文量级留足，如 2MiB，待样本校准），
  超限按 `MalformedResponse` 处理，不截断后当成功。
- 超时语义：reqwest `timeout` 为整请求总超时，与 httpx 分阶段不同（§1.4）；
  数值先照 §3 表，另设 connect 超时（如 `min(TIMEOUT, 3s)`）避免黑洞 IP 占满批量并发，
  最终按 V13/V18 样本调。
- 凭据与 token 不进日志；错误信息不回显密码/token（原版拨号把设备 payload 透传前端，
  Rust 版透传前应过滤，属 API 契约由 A 路定）。

### 7.2 用户正则：regex crate 垫片 / 拒绝策略

现状（`routes/config.py:83-102,319-325`）：PyPI `regex` 库执行用户 pattern+replacement，
flags 只认 `i/m/s`（其它字符直接判无效），`timeout=1s`（`BMUSERREGEXTIMEOUT`）防 ReDoS，
pattern ≤10000 字符、replacement ≤524288 字符。内部正则（realm 抽取 `device_client.py:59`、
token 剥标签 `:285`、手机号 `main.py:137`）都很平凡，regex crate 全兼容，无风险。
风险只在用户正则：Rust `regex` 是线性自动机，**不支持环视（lookaround）、反向引用（backreference）、
原子组/占有量词、模糊匹配**；替换语法也不同（Python `\1`、`\g<name>`、`\g<0>` vs Rust `$1`、`${name}`、`$$`）。

策略（推荐 a，b 为兜底开关）：

- (a) **regex crate + 转换垫片 + 明确拒绝**：
  - 编译前扫描 pattern，检出环视 `(?= (?! (?<= (?<!`、反引 `\1`-`\9`/`(?P=name)`、
    原子组 `(?>`、占有量词 `*+` 等不支持构造 → 返回明确错误
    （「该正则包含 Rust 版不支持的构造：环视/反向引用，请改写」），**绝不静默改义或当无匹配**。
    扫描需避开字符类与转义内的误报（如 `[(?=]`、`\(`），宁可漏检交给 regex crate 报错，
    也不要误拒合法 pattern；regex crate 本身对环视/反引会编译报错，垫片的价值是给出人话错误。
  - 替换串转换：`\g<name>`→`${name}`、`\g<0>`/ `\0`→`$0`、`\1`→`$1`、`\\`→`$$`（字面美元需转义核对），
    转换结果用样本单测锁死；转换不了的（如 `\g<1>0` 歧义）明确报错。
  - flags 对齐：只认 `i/m/s`，其它字符报错（对齐原版）；注意 Python `regex` 与 Rust `regex`
    在 Unicode 模式、`\d\w\s` 语义、`(?P<name>)` vs `(?<name>)` 命名组语法上的差异，
    命名组做语法转换或明确拒绝，二选一并写进错误文案。
  - 超时：regex crate 线性时间无 ReDoS，1s timeout 不再需要；但保留 pattern/replacement 长度上限
    与配置大小上限，防内存放大（报告 §4：配置预览双份×64）。
- (b) **fancy-regex 兜底**：仅当 V17 样本证明存量用户在用环视/反引时启用，
  且必须配执行超时（如独立线程 + 超时放弃，超时返回错误不写配置）——fancy-regex 回溯引擎
  无线性保证，原版 1s timeout 的防线不能丢。默认不启用，避免为未知需求引入 ReDoS 面。
- 无论 a/b：预览与写入必须用**同一份编译结果与同一份原文快照**（原版 mode 残留问题报告 P1-15），
  写入前结构校验（`config.py:118-131`）与写后回读相等校验（T-10）一并保留/补齐。

---

## 附：证据索引

- 设备原语：`backend/device_client.py:39-285`；共享客户端：`backend/http_client.py:24-29`；
  超时/常量：`backend/config.py:49-72`；allowlist/扫描原语：`backend/security.py:59-260`。
- 直连设备路由：`backend/routes/devices.py:314-329`（详情）、`:381-463`（短信/拨号）、
  `:477-683`（WiFi/SIM/转发）、`:688-716`（OTA 入口）；配置批量：`backend/routes/config.py:83-388`；
  扫描：`backend/routes/scan.py:146-288`；upsert：`backend/main.py:534-640`。
- 报告交叉引用：假成功 P0-8/P1-9、扫描凭据 P1-1、token 永不刷新 P1-7、IPv6 P1-10、
  Digest/正则两大难点 §5.4。本文件与报告行号不一致处以本文件实读行号为准。
