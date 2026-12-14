# 路线图与范围决定（roadmap）

- 落盘日期：2026-12-14
- 依据：用户决定（本文件 §1 原文落盘）+ 差距分析
  `lvyou_smsweb-ai-doc-gap-analysis-2026-12-14.md`（Top 10 / v1.1 / 不推荐
  §5）+ 阶段 0 报告 `lvyou_smsweb-rust-stage0-2026-12-14.md` + 本仓
  `docs/contract.md`（原版 32 条契约、F-01~F-25 修正语义）、
  `docs/device-protocol.md`、`docs/frontend-deploy.md`。
- 状态口径：**阶段 0 已完成；阶段 1 本轮进行中（A/B/C 三路并行写代码，
  D 路本文档按协调者已定路由契约先行落盘）。** 本文件中阶段 1 的路由、
  字段、配置默认值凡标注「实现中 / 待集成校准」者，均以协调者集成验证
  （构建、测试、mock 冒烟）后的实际代码为准，不得据本文宣称已完成。
- 真机口径：全部设备侧行为（Digest、`/ctrl` 命令应答、业务码）目前只有
  mock 假设，**未真机验证**（见 §7 样本清单）。

## 1. 用户决定（2026-12-14，原文落盘）

> 推送接收端放 v1.1，v1 按 Top 5 新增；v1 范围 = 原版对等 + 修假成功/P0
> + Top5（telhangup、askwfstore+delwf、restart+slotrst、
> stat+readcard+ping、HTTP 日志只读三件套）；推送接收端/收件箱/事件中心
> v1.1 不在本阶段实现只留设计占位；不推荐清单不做（恢复出厂/改 token/
> 写 AES/清空类/批量关 WiFi 关电/setapn/setplmn 批量/管道全量模拟器等，
> 以差距分析 §5 为准）。AI 文档只作新增参考、不全按文档。

配套原则（此前已定，一并有效）：原版一致优先，原版 bug 不是规格
（`docs/contract.md` §4 F-01~F-25）；AI 文档仅为新增候选来源，每项新增
须经用户确认才排期（`docs/frontend-deploy.md` §5 准入方法）。

## 2. v1 范围

v1 = 三部分叠加，缺一不算 v1：

### 2.1 原版对等

`docs/contract.md` §1 的 32 条契约入口逐条对等：静态/SPA、鉴权
（login/me/logout/health）、设备查询与 CRUD、号码、短信、拨号/TTS、
批量 WiFi/SIM/转发/增强转发、批量配置（读/正则预览/预设/写/回读回滚）、
OTA 查/升、扫描、条件 `/metrics`。字段名、状态码、错误文案按契约；
与原版不一致处只允许出现在契约 §4 修正语义清单内。

阶段 1 本轮只推进其中一部分（见 §5 阶段划分），对等补齐分布在后续
阶段；「v1 范围」是版本口径，不等于「阶段 1 一轮做完」。

### 2.2 修假成功 / P0

- 单台操作失败：真实 HTTP 状态码 + `{"detail":"..."}`，绝不 200 假成功
  （契约 F-01）；批量：HTTP 200 + `results[]` 逐台 `ok`，缺失 id 显式
  回填失败项（F-11），不静默消失、不缩水计数。
- 设备层业务码真判：无法确认的响应标失败/未确认，不冒充成功（F-02，
  业务码字段以 mock 录制与真机样本定版，未验证前不猜）。
- 其余 P0/P1 按契约 F-03~F-25 分阶段落地（永不离线、扫描凭据、刷新
  404、提示不可见、默认口令、改密失效、密码注入、token 不刷新、
  快捷键吞输入、确认集≠执行集、凭据明文落库、版本漂移等）。阶段 0
  已落地其中脚手架部分（默认口令拒绝启动、改密 API、配置字面解析、
  SPA fallback 后端半、token 哈希、统一错误），见 README「与原版刻意
  偏离」。

### 2.3 Top 5 新增（阶段 1 本轮目标）

按差距分析 §2 Top 10 的 #1–#5，路由契约已由协调者定版、B 路实现中，
登记在 `docs/contract.md` §7，前端接入清单在
`docs/frontend-deploy.md` 阶段 1 追加节：

| # | 功能 | 路由（详见 contract §7） |
|---|---|---|
| 1 | telhangup 电话挂机 | `POST /api/tel/hangup` |
| 2 | askwfstore+delwf WiFi 回读/删除 | `GET /api/devices/{id}/wifi/store`、`POST /api/devices/{id}/wifi/delete`；详情 `wifilist` 真调 askwfstore，失败带 `wifi_error`（修契约 F-18 stub） |
| 3 | restart+slotrst 整机/卡槽重启 | `POST /api/devices/{id}/restart`、`POST /api/devices/batch/restart`、`POST /api/devices/{id}/slot/{slot}/restart`、`POST /api/devices/batch/slot-restart`（批量上限 64、并发 4、错峰、逐台 results、缺失 id 显式失败） |
| 4 | stat 真实现 + readcard 补全 + ping 探活 | `GET /api/devices/{id}/stat`（禁批量轮询）、`GET /api/devices/{id}/card?slot=`（ICCID/IMSI 脱敏）、`POST /api/devices/{id}/ping`（touch lastSeen、300s 窗口派生 online/offline） |
| 5 | HTTP 日志只读三件套 | `GET /api/devices/{id}/http-log/switch\|count\|{index}`（只读、脱敏、审计；清空不做） |

另含阶段 1 地基（不算新增功能，是 Top 5 与后续对等的前置）：

- 通用 `/ctrl` 客户端：token 获取/失效重试、`cmd+p1..p7`、code 解析、
  批量并发、审计、危险确认、日志脱敏。
- mock 设备 binary（开发用，命令名 `mock-device`，见 README 占位说明）：
  全部 mock 假设未真机验证，只证明与自定假设一致。
- 用户正则垫片原型：`regex` 优先、`fancy-regex` 兜底环视/反向引用、
  替换语法转换（`\1`/`\g<name>` → `$1`/`${name}`）、1s 超时隔离；
  **原型阶段不接批量配置路由**，接线属后续对等阶段并需真实 pattern
  样本定版。
- 配置新增：`BMDEVALLOWLOOPBACK`（仅开发 mock 放行回环，生产不开）、
  `BMCTRLTIMEOUTMS`（`/ctrl` 超时，默认值待集成校准）。

## 3. v1.1 范围（本阶段不实现，只留设计占位）

首位大项：**推送接收端 + 短信收件箱 + 事件中心**（差距分析 §2 #9、
§3 裁决，约 9–15 人天）。本阶段不写接收路由、不建收件箱表、不下发
消息开关，仅在此登记设计约束，v1.1 立项时以真机样本复核：

- 出厂默认仅启用 501 短信推送，998 心跳/100 等需开开关；开关下发
  接口未验证，是 v1.1 前置样本项。
- 接收端必须快速回 2xx 且幂等去重（501 用 smsMD5）；业务消息失败
  设备指数退避重试；100 回非 2xx 会触发设备重连 WiFi，须慎重。
- 998 默认 110s：100 台约 7.8 万条/天，只更新 lastSeen，不全量落库。
- 与现有第三方转发二选一：setinf 多 URL 是轮询分流、不能与第三方
  转发并行；clean 模板推送体是自定义文本、无法按标准字段解析。
  选项：用户二选一，或 Rust 接收后再转发（v1.1 事件转发）。
- 鉴权无签名机制：路径 secret + 源 IP 网段 + devId 已登记 + 限流，
  绝不暴露公网（伪造 501 可注入假验证码）。
- 502/503 发送闭环、601–603 来电、620–623 去电、204/205/209 SIM
  状态随事件中心分批；641/642 按键不存内容，695 不自动拉录音，
  101/102 不为之开公网；TCP 自有协议与 SMTP 接收不做（§4）。

v1.1 其余候选（差距分析 §2 #6–#8、#10 及 §4 各方向，按价值/成本序，
每项仍须立项时经用户确认）：

| 候选 | 备注 |
|---|---|
| smskwft 短信关键词过滤批量 | white+空规则=全部不转发，UI 强制先设规则+二次确认+回读 |
| usrarg 用户参数批量 CRUD | 值默认打码、审计不记值 |
| querysms/querytel 本地库只读 + 存储开关组 | 短信全文隐私面：审计/脱敏/禁批量导出 |
| 转发结构化配置组（ask/setinf、allmsgcode、custmsg 按 msgId 管理） | 先真机确认与 `/saveForwardConfig`/PROPF 是否同一存储，只读先行，防双写打架 |
| 管道表达式静态校验（警告型）+ 模板库多预设/用户自存 | 只警告不硬拦（超 2048B 除外）；不做全量模拟器（§4） |
| dailyrst 每日重启（错峰随机化）、LED、寻音（服务端自动停、禁批量） | 防全 fleet 同小时雪崩 |
| chpwdadmin/chpwduser 改设备密码 | 强确认+逐台回滚预案，凭据链修好后才做 |
| slotpwr、askapn/askplmn、readcard 扩展、telanswer/telkeypress、telstart/stoptts、now/pingintvl/ackmax、httplog 其余只读件 | 批量版限制见 §4 |
| AES 只读查询、asktokenstrategy 只读 | 只读可做，写入不做（§4） |
| 配置快照/写前可恢复、正则样本导入导出、可视化编辑器 | 轻量版若进 v1 以立项确认准 |

## 4. 不做清单（以差距分析 §5 为准）

以下不提供入口、不预留接口、不提前改 schema；用户日后明确改判才重议：

| 功能 | 理由摘要 |
|---|---|
| factreset 恢复出厂 | 不可逆清全部配置，批量误触全队失联重配 |
| settokenstrategy 改 token 规则 | 算错永久锁死控制通道（ask 只读可 v1.1） |
| setaes AES 写入 | 开启后 ctrl 响应变密文、客户端不解密全队失效；key 明文传、遗失不可取回；文档 mode 语义自相矛盾（只读 v1.1） |
| 管道全量模拟器（57 函数求值） | 8–15 人天且追固件，模拟与真机不一致比没有更危险；静态校验替代 |
| 管道密钥托管（`$aesBase64` 等） | 扩大泄露面，未配置时设备静默明文 |
| devid/wifi 策略批量修改 | 改身份需重启、可能连带 token 变化，收益低事故面大（暂缓） |
| clearhttplog / storesmstelclear 清空日志/本地库 | 删证据，与审计/回查价值冲突 |
| AMR TCP 三件套 amrload/amrdata/amrend | 仅 TCP、停等流控最复杂，与 HTTP 上传重复 |
| findall UDP 发现 | 与已有扫描重复，两套发现逻辑维护成本；改为修扫描凭据透传 |
| wf 关 WiFi / slotpwr 关电源 / setapn/setplmn/simnet/slotnet **批量版** | 自断后路/脱管（暂缓；单台强确认亦待回连验证机制） |
| 录音全家桶自动拉文件、641/642 按键明文落库 | 合规与隐私面远超命令本身（暂缓/不做） |
| TCP 推送接收端、SMTP 接收、301 预留消息 | 成本高或固件未实现 |

## 5. 阶段划分

阶段口径与阶段 0 报告 §7、frontend-deploy §4 对齐，并按用户决定把
Top 5 提前进阶段 1（原「阶段 1 只读影子」扩为「地基 + Top 5」，
前端 Vue 迁移顺延到对等阶段，见下表注）。

| 阶段 | 交付物 | 验收 |
|---|---|---|
| **0 已完成**（2026-12-14） | 契约/协议/前端部署规格（docs 三件）+ 可编译脚手架（配置/鉴权/session/CSRF/health/SQLite/SPA fallback/统一错误）+ 9 集成测试 + deploy 模板 | `cargo build/test/fmt --check` 过；真实启动冒烟（默认口令拒绝、双栈 health、登录/me、未知 API JSON 404、DB 0600）。见阶段 0 报告 |
| **1 本轮（进行中）** | 通用 `/ctrl` 客户端 + mock 设备 binary + 正则垫片原型（不接批量配置路由）；设备列表/详情对等起步（detail `wifilist` 真调）；Top 5 全部路由（contract §7）；新配置 `BMDEVALLOWLOOPBACK`/`BMCTRLTIMEOUTMS`；本文档 + 契约登记 + 前端接入清单 | 以集成验证为准：构建/测试过；mock 下 Top 5 逐条冒烟（成功、设备失败真实状态码、批量逐台 results、缺失 id 显式失败、确认缺失拒绝、脱敏与审计可见）；正则垫片原型用例（环视/反引/替换转换/超时隔离）。**mock 通过 ≠ 真机兼容**，验收结论必须带此限定 |
| **后续 A：对等补齐** | 扫描、短信、拨号/TTS、批量 WiFi/SIM/转发/增强转发、批量配置（正则垫片正式接线+预览快照+回滚检查）、OTA、号码/groups/别名/分组/删除、metrics、审计日志；契约 F 系列剩余项 | 契约测试主体过（contract §5）；mock 场景全过；失败不假成功逐端点验证；与原版同 DB 单写者切换/回滚演练 |
| **后续 B：前端 Vue 迁移** | Vue 源码整体迁移（不重写）+ F1–F8 修复（401 递归、提示挂载、快捷键过滤、用户名透传、密码不 trim、会话恢复三态、查 `ok`、删死代码/假趋势图）+ Top 5 UI 接入（frontend-deploy 追加节清单）+ rust-embed 嵌入 | 深链刷新不踢登录、提示可见、快捷键不吞输入、Top 5 逐项 UI 走查、缓存头、chunk 体积实测回填 |
| **后续 C：真机校准** | 按 §7 样本逐项校准 Digest/业务码/编码怪癖/Top 5 应答；修正 mock 假设与契约标注 | 真机验证清单（device-protocol §6 V1–V18 + §7 本文件补充项）逐项留证据；未过项不得宣称兼容 |
| **后续 D：部署单二进制** | rust-embed 单文件发布、多架构矩阵、systemd/Docker 实跑、升级/回滚/备份恢复演练、CI 单流水线 | 健康门自动回滚、备份→删库→恢复演练、沙箱下扫描可用、版本单一源校验 |
| **v1.1** | §3 清单，推送接收端首位 | 立项时另定验收；前置真机样本（开关下发、501 字段、clean 模板体） |

注：后续 A–D 的先后可按真机样本到位情况调整（真机校准可与对等补齐
交错），但「对等未验收不准入 v1.1 新增」不变，用户明确批准插队除外。

## 6. 工期口径更新

- 基线（上一轮估算，单人熟练 Rust、生产可用）：**35–50 人天**。
- v1 新增（Top 5 + 通用 ctrl 层 + 正则垫片 + 配置快照类地基，
  差距分析 §2）：**+7–11 人天**，叠加在基线之上。v1 总口径即
  约 42–61 人天量级（两区间直接相加的粗口径，真机联调等待不计）。
- 阶段 0 已消耗：脚手架与三份规格（基线内的契约/架构部分），剩余
  大头仍是设备层对等（扫描/批量/Digest）与真机验证，量级判断不变。
- 阶段 1 本轮已消耗（进行中）：v1 新增中的地基部分——通用 `/ctrl`
  客户端、mock binary、正则垫片原型——正是 +7–11 人天里最前置的
  一块；Top 5 单命令本身便宜（差距分析逐项 0.2–2.5 人天），贵在
  地基与验收。阶段 1 集成完成后，v1 新增剩余量级为 Top 5 的 UI
  接入（随前端迁移）、真机校准返工与对等阶段的垫片正式接线，
  不再是整块 7–11 人天，但**在集成验证与真机样本回来前不下调
  总口径**，避免把 mock 自证当进度。
- v1.1 参考：首批（smskwft/usrarg/querysms-querytel/转发结构化/
  管道静态校验与模板库）约 8–13 人天；推送接收端大项单独
  9–15 人天。均不含真机联调等待。

## 7. 真机 / 样本需求清单

没有这些样本，设备层只能对 mock 自证。按优先级（差距分析 §6 +
device-protocol §6 V1–V18 合并去重，抓取时注意脱敏：密码、token、
ICCID/IMSI、短信全文不进仓库、不外发）：

1. **Digest challenge 全形态**：一台可牺牲真机抓 `GET /mgr` 未认证
   应答的 `WWW-Authenticate` 原文（realm/algorithm/qop/nonce/opaque
   有无与取值形态）、带认证请求的成功应答；确认无认证首请求是否
   执行副作用（短信/OTA 双发风险）。
2. **token 形态**：`getHtmlData_passwdMgr` 返回的 token 字段形态与
   编码、`/ctrl?token=` 失效时设备回什么（状态码/code）、改设备
   密码后旧 token/Digest 失效时序。
3. **Top 5 各命令应答**（成功 + 业务失败各一份，含 HTTP 状态码与
   body 原文形态）：telhangup、askwfstore、delwf（删非当前/删当前
   热点各一）、restart、slotrst（实际耗时）、stat 全字段（信号单位、
   卡槽状态枚举）、readcard 双卡（ICCID/IMSI 字段名与空卡形态）、
   ping、askreqlog/askhttplogcnt/askhttplog（条目结构、是否含
   URL/密钥片段、index 越界应答）。
4. **原版对等命令应答**：sendsms、teldial、apadd、updatePhnum、
   saveForwardConfig、chkNewVer/updOtaOnline、getHtmlData_index、
   PROPF 读/写——成功与失败的业务码字段（success/code 语义定版，
   契约 F-02）。
5. **正则样本**：实际在用的服务端 pattern/replacement/flags 若干
   （含环视/反向引用实例），决定垫片覆盖面——差距分析点名最关键
   样本。
6. **配置脱敏样本**：一台设备完整 PROPF（主 JSON 键集、模板区
   msgId、消息开关字段、现行转发 method），密钥类值打码后提供；
   确认 custmsg/setinf 与 PROPF/`/saveForwardConfig` 是否同一存储。
7. **现网状态**：是否已启用 AES、token/devid 策略是否改过默认、
   固件版本分布、双卡/单卡占比。
8. **v1.1 前置样本**（v1 不阻塞）：501 推送实际字段与长短信分片、
   clean 模板推送体形态、消息开关下发接口、998/100 形态、
   querysms/querytel 存储开/关与中文短信返回、502/503 关联键。

## 8. 文档维护约定

- 路由契约以 `docs/contract.md` 为准（阶段 1 新增登记在 §7），
  前端接入以 `docs/frontend-deploy.md` 为准，范围/阶段/工期以本
  文件为准；三者冲突时先改本文档口径再改其余，不留双口径。
- 每阶段集成验证后回填：实际路由/字段/默认值与契约登记的差异、
  测试与冒烟证据、未验证项。未回填前，阶段状态保持「进行中」。

## 阶段 2 完成登记（2026-12-14）

后端核心功能对等完成：扫描与设备管理、短信/拨号/WiFi/SIM/OTA、
转发与批量配置、审计/限流/metrics。cargo test 96 passed，
mock+主服务真实冒烟通过（含配置回滚）。前端完整迁移为阶段3，
推送接收端仍为 v1.1。详见阶段2报告。

## 9. 阶段 3 完成回填（2026-12-14）

前端 Vue 迁移 + F1-F8 + Top5/改密/审计 UI + rust-embed 单二进制 +
部署（install/systemd/Dockerfile）已完成，cargo test 101 passed，
前端 build 成功，mock+嵌入冒烟通过。后续 B（前端迁移）与后续 D
（部署单二进制）主体完成；剩余：真机校准（后续 C）、Docker 实跑、
多架构发布、浏览器 UI 实测。详见阶段3报告
`lvyou_smsweb-rust-stage3-2026-12-14.md`。v1.1 推送不变。

## 10. v5.1.1 修复记录（2026-12-14）

v5.1.0 独立复核（对照原版 `8fb613d` 与绿邮 API 指南 v165.1）复现
10 项问题，v5.1.1 逐项修复（清单占位，以集成验证报告为准；
**真机未验证**，复核建议先单机联调、暂缓批量写入不变）：

1. WiFi 预览绑定设备实例身份，替换/消失后旧预览失效，并发提交只
   有一个获得执行权。
2. 短信首次点击即保存请求号与内容指纹，结果不明原样重试复用原号，
   明确再发才分配新号。
3. 拨号/挂机保留设备消息类型，区分已受理/执行完成/明确失败/未知。
4. 转发配置无成功证据（空体等）标未确认，不计入成功数。
5. 双槽无卡号码移出发送候选并标不可用，历史保留。
6. 详情补齐当前 WiFi/信号/固件/运营商，型号与固件、PLMN 与运营商
   名分开。
7. 删除已存 WiFi 后回读核对，仍存在提示未确认。
8. HTTP 日志末条返回无记录，不误报网关错误；其余业务错误保留。
9. OTA 检查/下发/回读分开，检查超时不解释为升级已触发。
10. 删除末页唯一设备后夹紧页码重取（设备与号码列表）。

部署与版本（D 路）：版本三处对齐 5.1.1（Cargo.toml、
frontend/package.json、health `VERSION`；health 自 v5.1.1 起返回
完整三段版本，不再是原版 `"5.1"`，监控写死旧值需更新）；Docker
env 统一到 `deploy/.env`，compose 命令显式
`--env-file deploy/.env -f deploy/docker-compose.yml`（先
`config --quiet` 核验；本机无 docker，未实跑）。升级：旧库首次
启动自动迁移（升级前仍备份 DB），升级前生成的预览失效需重新
生成，systemd env 路径不变。v1.1 范围（§3）不变，推送接收端
仍不在本版。


## 8. v1.2 / v5.2.0 落地（2026-12-14，用户确认）

原 §3 v1.1 首位大项已按用户确认提前实现并升版 5.2.0：推送接收、
短信收件箱与发送跟踪、通话/事件中心、心跳在线、增强转发 UI、
接入向导与 UI 一致性专项。约束不变：与第三方转发二选一、开关
下发未真机验证、不自动改设备配置、只内网+密钥。详见
docs/contract.md §9 与 v5.2.0 报告。
