# 5.9.6 稳定性修复（现行，优先于历史说明）

- 收件箱、发送记录、事件、通话和审计查询的页码、每页数量及设备 ID 必须为正整数，非法值返回 400。未指定分页时沿用默认值，每页数量仍按原上限限制。收件箱、发送记录、事件和通话的搜索词最多 500 个字符，审计动作名称最多 64 个字符。收件箱未读筛选支持 1/0、true/false 和 yes/no。
- 备份列表提供的 before 必须是正整数，仅返回 ID 更小的版本。事件与通话接口的起止时间均为包含边界的 Unix 秒，网页按浏览器本地时区将结束分钟换算到该分钟的第 59 秒。
- 改密返回 401 时，网页复核当前会话。当前密码输错可留在原页修正，会话失效需重新登录。
- `GET /api/inbox?read_scope=1&q=...` 在未指定设备时返回 `read_scope`，含 `q`、`through_id`、`unread` 和 `expired`。范围覆盖匹配的全部未读页，`unread_count` 仍为全局徽标数。网页确认后将该对象原样提交到 `POST /api/inbox/read-matching`。同一个事务内复核范围、条数和超期数，范围变化返回 409，成功返回 `ok`、`updated` 和 `unread_count`。后到的更高 ID 不受影响。旧 `read-all` 支持全局或按设备标记，拒绝带搜索词或范围上限的请求。
- `GET /api/events` 和 `GET /api/calls` 对无效的设备 ID、时间戳和反向时间范围返回 400。网页验证页码、总数和结果明细，加载失败时保留原页。
- 短信去重冲突返回 409、`deduplicated=true` 和 `dispatched=false` 时，本次未下发。用户主动重发被拒绝时保留原请求号，网络中断或下发状态不明时仍跟踪本次请求。
- 批量操作按提交的设备 ID 逐项核对。结果缺失、重复或未确认时不计成功。预览未涵盖完整设备集时不能执行。切换筛选清空选择，正常翻页保留选择及对应设备实例。
- 推送接入支持粘贴含端口的地址。密钥请求头使用 `/api/push/device`，路径密钥使用 `/api/push/{secret}`。面板环境变量和数据路径规则见 [部署说明](../deploy/README.md)。

# 5.9.0 和 5.9.1 的兼容约定

- 首次设置和登录仍为单 UI 密码模式。全新库有效 `BMUIPASS` 直接登录；留空则默认免码引导；已有密码、受保护的未完成首设及数据保留不变。明确完成首设与被动会话恢复区分，不让旧注销状态遮盖新会话。自定义 CSRF Cookie 保持校验。
- 登录、首设完成、`GET /api/me` 新增 64 位十六进制 `session_generation`，为非授权会话标识，不是 token 或 CSRF。新网页 `POST /api/logout` 携带 `X-Session-Generation`；当前 cookie 对应代际不匹配时 409，不改变会话、不清 cookie。匹配时仍要求原 CSRF，成功撤销服务端会话但不返回清 cookie 的响应，避免延迟注销覆盖另一个标签页的新登录；已撤销 cookie 不可继续认证。旧客户端省略该头仍可 200 清 cookie。无效/无会话注销幂等处理，不逐次新增持久审计，仅实际撤销有效会话记审计。明确成功登录/首设且 /me 证实新会话后清除旧标记。
- 设备端返回明确与登记不符的硬件身份时拒绝继续操作、标记身份冲突（保留最后历史接触时间、显示离线，须重新扫描确认才解除），而不是刷新旧设备或写入新设备数据。缺少身份字段的旧固件只能报告未验证的地址可达性，保留兼容；不得将可达等同已确认实际硬件。手动读设备状态、卡片、详情、探活、HTTP 日志等支持绑定 `expected_instance_id`；新网页默认绑定并丢弃与当前详情/会话不符的响应。
- SMS 按发送实例/卡槽与规范化内容统一处理新旧客户端并发，同时绑定单条请求 ID。历史台账仅用于安全回放，不因旧指纹缺失重新下发；不确定结果应先查台账和回执。确需重新发送同内容且旧记录未知时，须核实设备后使用新的请求 ID 并明确传 `confirm_resend:true`；旧请求号仍仅回放，不以新传输参数覆盖已有台账。推送去重兼容旧哈希，同一已登记实例换 IP 不产生重复收件；未绑定来源互相隔离，历史无来源凭证无法安全推断。
- WiFi SSID 解码保留实际大小写和首尾空格；删除当前连接时警告失联风险，不把 SSID 存在当成密码已验证。
- 默认配置读取若无法保证脱敏则拒绝。正则、配置备份及回读比较拒绝重复键等歧义形态；转发回读必须按具体字段、方式与清空值验证，不用任意标量出现来证明结果。仅设备明确受理与实际回读验证区分。
- 已存在历史可选表的新增列在启动迁移时安全补齐；旧版合法备份可标识可迁移恢复，当前快照仍严格核对业务表、必要字段、凭据及源表清单。旧版可恢复不等于当前版已验证。
- 服务重启后标记上一进程未完成扫描为中断，保留已写入设备，不自动再次扫描或复用凭据。前端代理异常响应不会冒充短信已读、列表为空、备份成功或恢复成功。
- 浮动镜像标签推广按仓库串行并重新检查 main。固定正式标签和旧发布标签仍不可变，升级保留原卷，完成新版本备份与验证后再更新。

# 5.8.0 单管理员密码登录契约（现行）

- 网页首次设置只需设置、确认 UI 密码，登录仅提交 `POST /api/login {"password":"…"}`。不提交用户名，服务端使用已有 `BMUIUSER`（默认 `admin`）作为会话、审计和旧 API 内部身份。
- 旧 API 客户端仍可显式传 `username`，此时必须匹配部署配置；非字符串（含 null）拒绝为 400。密码原样校验（不 trim），不能以省略密码替代鉴权。
- 两种请求共享单管理员失败限流（每 IP 5/60 秒，管理员 10/600 秒），既有口令哈希、会话/CSRF、数据保留不变；改密将哈希、CSRF 密钥和所有会话撤销合并为单一事务，与并发登录互斥。
- `/api/me`、登录成功响应、首设 inspect/complete 的 `username` 兼容字段仍保留；新网页不再展示或要求该字段输入。以下历史章节的原版登录描述以本节为准。

# 5.8.0 主支审查修复（版本号不变）

本节覆盖以下历史行为说明。保持既有密码、SQLite 数据和默认免码首设规则。

- 登录、首设成功及 `GET /api/me` 返回实际 `csrf_cookie_name`（非密钥），前端按实际名称读取 CSRF Cookie。认证和 CSRF Cookie 名必须为不同且合法的 HTTP token。会话未确认注销时不显示成功、不自动恢复旧会话；API 响应禁止缓存。
- `POST /api/devices/{id}/alias|group` 须携带 `expected_instance_id`。基础转发 `POST /api/devices/batch/forward` 须传覆盖全部目标的 `expected_instances` 对象，键为设备 ID、值为选择时的实例标识，缺失/不完整 400、身份变化 409。配置读取、正则/预设预览和增强转发预览也支持此映射；网页默认携带。
- `POST /api/config/backups/list|create|compare|restore` 全部要求 `device_id` 与选择时的 `expected_instance_id`。失效选择须重新选择并确认，不自动套用更换后的设备。
- 正则/预设预览以实际原文候选计算并校验，仍只展示脱敏原文、结果及差异。若可见预览与实际操作不一致、敏感配置将变化或 JSON 有重复键，拒绝该目标。写入重新核对原文与候选摘要、设备身份及端点，旧版未执行的预览需要重新生成。
- `POST /api/sms/send-direct` 的设备 HTTP 5xx 是下发结果未知而非明确失败；带发送卡实例/号码的客户端请求标识与发送台账绑定，同一标识不得换发送卡重用。使用原请求参数查询结果，禁止盲目重发。确切回执须校验提供的卡槽/对端号码，已送达分段不得回退为待定。挂机可传 `expected_number`。
- OTA 触发前持久登记设备实例和目标版本；未确认或受理后阻止重复触发，直至回读明确目标版本或明确拒绝。设备回读错误不能伪装成已升级。请先核对设备状态，不以重复点击解决待确认。
- WiFi SSID 按大小写及空格精确匹配；明确受理并回读发现 SSID 仅表示设备存在该网络，不证明密码已经更新（`status:accepted`, `verified:false`, `ssid_present:true`）。设备空白/HTML 应答不视为确认。
- 数据库快照校验业务表、关键列、凭据形态和 SQLite 完整性，复制过程核对源库表/列；无效快照不得触发删除历史备份。历史版本迁移仍按旧版结构校验。备份保留设置与清理互斥。
- 登录后 `GET /api/scan/active` 可恢复运行/保存中的扫描；已被替换的 DHCP 地址不再被标为在线或提供可用号码。未绑定通话事件按来源隔离；毫秒时间戳统一折算为秒。

# 5.6.4 首次设置

全新空库未预设 `BMUIPASS` 时，默认允许浏览器直接设置管理员密码（含域名/反代，首次可被抢占），可设 `BMSETUPMODE=lan` 限制内网直连，或显式设置 `BMSETUPMODE=code`，通过数据目录的 `<BMDB>.setup-code` 读取一次性设置码。已签发设置码但尚未完成初始化的旧库继续带码，重启换码。已初始化的数据库沿用原密码。`BMREQUIREDB=1` 时拒绝空库和未完成设置的数据库。

内网保护免码模式要求直接内网 HTTP 同源请求（字面 IP Host、Origin 验证、拒绝常见转发头）。全局 IPv6 须核对 TCP 本地目的地址/端口、本机有效接口及明确的同链路前缀和无冲突直连路由；不能确认则拒绝。开放模式仍检查浏览器同源请求（兼容经反代的公开地址），不是身份认证；不应将待初始化的实例暴露到公网或不可信网络。历史 LAN 标记默认保留；只有部署端明确选择开放模式且仍为符合空库首设条件的 LAN 待设置库才转换，设置码标记和已有密码不转。

| 接口 | 行为 |
|---|---|
| `GET /api/setup/status` | 公开返回 `ok`、`version`、`required` 、`code_required` 和实际首设 `mode`（`open` / `lan` / `code` / null）。原布尔值保持兼容，不能区分开放与内网免码。不返回设置码、账号或网络信息。旧服务没有 mode 时根据 code_required 兼容判断；两者皆缺失时按原带码流程处理。 |
| `POST /api/setup/inspect` | 免码模式 JSON `{}`，带码模式 JSON 提交 `code`，验证后返回 `username` 和 `deployment`。已登录用户仍通过 `GET /api/deployment` 查询。 |
| `POST /api/setup/complete` | JSON 提交 `password`，带码模式另提交 `code`。密码至少 8 个字符，拒绝全空白、默认密码和已知占位值。事务内核销初始化标记、保存密码哈希并建立会话；成功后按登录接口写入会话与 CSRF Cookie。|

设置期间，其余 API 仅开放健康检查。两个 POST 接口共享来源 IP 的错误尝试限制，每 60 秒最多 5 次。非许可网络或错误/失效码返回 403，超过限制返回 429，已完成初始化返回 409。请求体上限为 16 KiB，首设响应禁用缓存。部署诊断中的 `checks.dbWritable` 表示能否开启写事务，`checks.directoryWritable` 表示目录探测，两者可为未知，不应替代实际数据库提交与独立备份。

# 5.5.10 设备发现与部署诊断

- 登录后 `GET /api/deployment` 的 `networkMode` 仍表示部署声明。新增 `network` 提供网卡推测、候选范围、警告和可空的 `automatic`，`checks` 返回数据库写入检查、挂载迹象、原库保护、升级备份和面板 IPv6 监听状态。公开健康接口不返回这些信息。
- `POST /api/scan/start` 的 `cidr` 可填单个私有 IPv4 或 /22 至 /32 的 IPv4 私网。缺省时优先采用 `BMSCANCIDR`，然后尝试唯一可用网段。不明确时返回 400 并要求指定范围。页面会把已经确认的范围一同提交。设备端口默认 80，连接超时默认 600 毫秒，可选 50 至 2000。只接受登录会话或受支持的认证方式，权限和速率限制保持不变。
- `GET /api/scan/status/{scan_id}` 新增 `failure_reasons`。字段 `unreachable`、`timeout`、`unrecognized`、`auth_failed`、`other` 为汇总计数，合计等于 `failed`。旧任务缺少分类时计入 `other`。入库失败仍以 `save_failed` 单独报告。

# 5.5.9 安全与健壮性修复（行为变更）

本次未新增/删除接口，均为行为收紧，属审计修复：

- 设备 HTTP（`/ctrl`、`/mgr`、`/api/push` 之外全部设备访问）：Digest `realm` 不是 `asyncesp` 一律判认证失败（此前仅配置/短信路径校验，`ctrl.rs` 漏校验）；设备响应体改为流式有界读取（2 MiB，超限立即中断，不再先全量读入）；`comm_routes`/`config_routes` 的独立 HTTP 客户端补 `.no_proxy()` 且构造失败 fail-fast（不再降级为带重定向的默认客户端）。
- 批量配置写入（`/api/devices/batch/config/write` 等，`Transform::Regex`）：写前比对主 JSON 内所有「预览中被打码」的敏感值（含 `is_config_secret_key` 标量、`is_config_url_key` 的 userinfo/敏感 query、普通字符串与模板段里的 `Bearer xxx`/`token=xxx` 等），只要这些值相对原文发生变化即拒绝写入（`ok:false`，不落快照、不下发设备）；**可见部分**（URL 域名/路径、嵌套对象里的非敏感字段）变更照常放行。
- `POST /api/logout`：cookie 会话有效且未过期时仍须携带匹配的 `X-CSRF-Token`，缺失/不匹配返回 403（会话过期/不存在仍 200 清 cookie）；`get_session` 出现 DB 错误时返回 500（不再 fail-open）。
- 正则替换：线性引擎新增累计展开预算（64 MiB，防 `(?:)` 空匹配 + 超长零展开模板打满 CPU）；回溯引擎全局并发上限 4，满额时在超时预算内等待空位而非立即失败，线程循环内检查 deadline；超过上限返回超时错误。
- 分页：`/api/devices`、`/api/audit`、`/api/numbers` 的 `page` 乘法改饱和运算（大页码不再溢出）。
- 进程信号：`SIGTERM` 现在触发优雅停机（排空在途请求，最多等 10 秒后退出）。
- 数据库锁：所有 `db.0.lock()` 统一经 `Db::lock_conn()`（持锁线程 panic 导致锁毒化时自动 `clear_poison` + `ROLLBACK` 残留事务后恢复，不再整站 500）。
- 前端：WiFi 删除返回 502 `unconfirmed` 时改为警告提示并仍执行回读核对；`auth.restore()` 增加序号防在途响应覆盖新会话；`_readCookie` 对非法 `%` 序列回退原值不再抛 `URIError`。

# 5.5.8 接口变更

本次仅调整行为，未新增或删除接口。

- 配置预览（`/api/devices/batch/config/preview`、`/api/devices/batch/config/preset/preview`）只对脱敏文本执行用户正则，`original`/`replaced`/`diff` 不再包含明文凭据；`original_hash` 仍是原文哈希，`replaced_hash` 为脱敏替换结果哈希。预览新增审计记录（`action=config_preview`）与按客户端 IP 的限流（30 次/60 秒）。
- 正则替换结果上限 8 MiB，超限返回错误（不产出部分结果）。
- 设备 Digest 应答 `realm` 不是 `asyncesp` 时判认证失败。
- `POST /api/devices/{id}/wifi/delete` 回读未确认返回 502（`ok:false`、`status:unconfirmed`、`unconfirmed:true`）。
- 通话事件负错误码不再按 0 处理。

# 5.5.7 删除与历史查询

本节优先于下方旧版对照表。登录和 CSRF 要求不变。删除前从设备列表或详情读取 `instance_id`，打开确认框时保存。收到设备变化提示后必须重新选择并确认，禁止自动改用新标识重试。

| 接口 | 必填参数 | 结果 |
|---|---|---|
| `DELETE /api/devices/{id}` | 查询参数 `expected_instance_id`，仅传一次 | 标识缺失或重复返回 400，设备不存在返回 404，已替换返回 409 |
| `POST /api/devices/batch/delete` | `{"device_ids":[12],"expected_instances":{"12":"确认时的实例标识"},"confirm":true}` | 标识映射缺失或不完整时整批拒绝。完整请求逐台校验，检查 `results` 中各台的 `ok` 和错误信息 |
| `POST /api/devices/{id}/wifi/delete` | `{"ssid":"热点名称","expected_instance_id":"确认时的实例标识","confirm":true}` | 缺少标识返回 400，设备已替换返回 409。删除后仍需看 `verified` 和 `status`；回读未确认返回 502（不再 200+`ok:false`），`status` 为 `unconfirmed` |

- `GET /api/operations` 默认返回当前实例的时间线，`archived=true` 查询归档记录。归档包含旧版未绑定记录及已替换、已移除设备的记录。
- 收件、发送、事件及通话列表按 `device_id` 筛选时仅返回当前实例。无筛选时保留历史记录。短信的 `instance_id` 和 `current_instance` 用于区分当前、历史及未绑定记录。
- HTTP 日志开关、数量与明细读取成功会更新对应实例最近在线时间。读取失败或等待期间设备被替换不会刷新新设备。

# 5.8.0 运维修复接口补充

- OTA 检查与 WiFi 预览支持 `expected_instances` 完整设备 ID → 实例标识映射。网页在选择时保存并提交，旧脚本省略时仍兼容。
- OTA 升级在 SQLite 留下未确认占位，超时、服务错误或版本回读未确认时跨重启保留并阻止重复下发。检查成功但占位未确认的行返回 `pending:true`、`status:"pending"`、`currentVer`、`newVer`、`instance_id`、`pending_claim`。后者是字符串，不应转为 JS 数字。
- `POST /api/devices/batch/ota/resolve` 仅用于人工核实设备已停止升级后解除未确认占位，要求登录/CSRF、`confirm:true`、`deviceId`、`expected_instance_id`、`expected_current`、`expected_candidate`、`pending_claim`，所有字段取自刚刚检查的该行。服务端再次读取设备当前版本并比对占位；冲突拒绝。成功返回 `ok:true,status:"resolved"`，不下发升级；须重新检查并确认后再升级。
- WiFi 下发回读存在目标 SSID 且设备明确受理时返回 `ok:true,status:"accepted",ssid_present:true,verified:false`，不声称密码生效。SSID 大小写和首尾空格精确保留。
- 短信新客户端提交 `expected_instance_id` 与 `expected_number` 时，这两项均纳入发送请求指纹；同请求号的结果查询需要原条件。旧客户端仍支持无绑定的查询。设备 HTTP 5xx 标记结果未知，后续回执可继续推进原台账。
- 挂机同样支持 `expected_number`，用于拒绝卡槽号码已变化的旧确认。

# 5.5.6 接口补充

- 发送短信、拨号、挂机、单台 SIM 修改支持 `expected_instance_id`。批量 SIM 修改和 OTA 升级支持 `expected_instances`，键为设备 ID，值为登记实例标识。OTA 检查逐台返回 `instance_id`。网页发送这些参数，旧客户端可省略，建议更新客户端以保护用户确认到提交之间的设备变化。
- `GET /api/sms/sent` 的在途记录在租约内显示 `pending`，过期显示 `unknown`，筛选和分页采用同一规则。结果未知时先核实设备或等候回执，不自动重发。
- `GET /api/probe-policy` 的 `last_round` 为空或含结束时间 `finished_ts`（Unix 秒）、常规轮耗时 `duration_ms`、已刷新 `refreshed`、未刷新 `failed` 及复查恢复数 `recovered`。已刷新数包含复查恢复。
- `GET /api/operations?status_only=true` 仅查询已登记设备状态，供跨页提醒使用，不访问硬件。登录后 `GET /api/deployment` 增加运行架构 `arch` 和本进程运行秒数 `uptime_seconds`。
- `POST /api/database/verify` 接收列表返回的 `{"name":"manual-1700000000.sqlite"}`，只读检查单个备份。返回 `name` 和 `health`，列表状态包括 `verified`、`unchecked`、`invalid`、`unavailable`。校验和创建备份互斥，忙时返回 409。

# 5.5.5 接口补充

- `POST /api/sms/send-direct` 用单个收件号码，正文最多 500 字。每条新短信生成独立 `client_request_id`，查询使用原参数及 `replay_only: true`。请求缓存过期后仍检查发送台账，已有记录时同号异内容拒绝。同号没有台账、只有过期占位时，普通提交仍可能下发。
- 短信和 `POST /api/tel/dial` 可携带字符串 `expected_number`，校验目标卡槽最近上报的号码。网页默认携带，不能代替设备实时确认。
- `POST /api/devices/batch/ota/upgrade` 在 `device_ids`、`confirm: true` 外可传 `expected_versions`，例如 `{"12":"v128"}`。传入时要求覆盖所有目标设备，逐台复核版本。未提供时兼容旧客户端。以逐台 `upgrade_status` 和 `upgrade_triggered` 判断是否已触发，预检超时不能视为已升级。

# 5.4.0 接口增量

健康检查版本为 5.4.0。以下运维接口要求登录，写请求沿用项目的 CSRF 规则。

- GET /api/operations 返回 total、online、warnings、window、ts 和连续七日的 days，时间单位为秒，缺失的在线率或信号为 null。
- POST /api/config/backups/list 接收 device_id 和可选 before，每页最多 20 条，返回 items、more、confirmed。
- POST /api/config/backups/create 接收 device_id，返回 snapshot_id。
- POST /api/config/backups/restore 接收 device_id、snapshot_id 和布尔值 confirm=true。相同配置跳过写入，身份不符时拒绝恢复。

以下为原版对照资料，旧版本号仅用于追溯。

# lvyou_smsweb Rust 重写契约清单（阶段 0 · A 路）

- 基线：原版仓库 `lovexme/lvyou_smsweb` HEAD `8fb613d6179986ecb51c79159b7de5a900e6f880`（只读核对，工作区干净）。
- 依据：原版代码逐文件静态提取 + `lvyou_smsweb-multi-agent-review-rust-2026-12-14.md`。**未引用任何外部 AI 文档，未发明新功能。**
- 验证程度：**静态提取，未运行时验证**（本机无 fastapi，未连真机）。凡框架默认行为（422 形状、HEAD 自动注册、`/docs` 等）标注「框架默认·未验证」；设备侧协议（Digest realm、业务码）标注「需假设备/真机」。
- 原则：**原版一致优先；原版 bug 不是规格**。与原版不一致处全部收敛到 §4「修正语义清单」，逐项给出 Rust 版修复后行为；§4 之外一律逐字段对等（含错误文案、状态码、字段名大小写）。

## 0. 全局约定

### 0.1 路由计数口径

| 类别 | 数量 | 说明 |
|---|---|---|
| 装饰器路由 | 30 | `GET /` + 29 个 `/api/*` |
| 条件路由 | 1 | `GET /metrics`，仅 `BMMETRICS_TOKEN` 非空时注册（`backend/main.py:436-501`） |
| 静态挂载 | 1 | `/static/*`（`backend/main.py:516`） |
| **契约入口合计** | **32** | §1 逐条列出 |
| 框架自动路由（不计入） | 3 | FastAPI 默认 `/docs`、`/redoc`、`/openapi.json`（`main.py:350` 未关闭）；不在公开名单内，受鉴权中间件拦截。框架默认·未验证。Rust 版处置见 F-24 |

### 0.2 鉴权 / CSRF 简写（§1 表格用）

中间件 `token_auth_mw`（`backend/main.py:391-412`）在所有路由之前执行：

- **公开**：`OPTIONS`（任意路径）、`/static/*`（任意方法）、`/`、`/api/login`、`/api/health`；`/metrics` 仅在启用时加入公开名单（`main.py:382,440`），但另有 metrics token 中间件把关（§1 #32）。
- **鉴权（下表记「token」）**：其余全部路径（含 `/api/logout`、`/api/me`、未知路径、`/docs`）必须带有效 token，否则中间件直接返回 `401 {"detail":"未登录或登录已失效"}`；token 存在但已过期返回 `401 {"detail":"登录已过期，请重新登录"}` 并删 token。**未知路径未登录先得 401、登录后才得 404**，Rust 版须保持此顺序。
- **CSRF（下表记「cookie 时 CSRF」）**：仅当 token 来自 cookie 且方法 ∈ {POST,PUT,PATCH,DELETE} 时校验请求头 `X-CSRF-Token`，缺失/不匹配返回 `403 {"detail":"CSRF token 缺失或不匹配"}`（`main.py:388,407-411`）。Bearer 鉴权豁免 CSRF；GET/HEAD/OPTIONS 豁免。
- token 提取优先级：`Authorization: Bearer <token>` 优先于 cookie（`main.py:188-205`）；`Bearer ` 前缀大小写敏感，token 两端空白被 strip。

### 0.3 错误信封

| 来源 | 形状 | 说明 |
|---|---|---|
| 业务 `HTTPException` | `{"detail": "<中文文案>"}` | 文案逐条见 §1，属契约，前端直接展示 `detail` |
| 中间件 401/403 | `{"detail": "..."}` | 见 §0.2 |
| Pydantic 校验失败 | `422 {"detail":[{type,loc,msg,input,...}]}` | 框架默认·未验证。注意 `input` 会回显请求值（含 WiFi/SMTP 密码），Rust 版须脱敏（F-25） |
| 未处理异常 | `500 {"detail":"服务器内部错误 (ref: <8位hex>)"}` | `main.py:163-170`；`HTTPException` 不被吞 |
| 路径不存在（已登录） | `404 {"detail":"Not Found"}` | 框架默认·未验证 |
| 方法不匹配 | `405 {"detail":"Method Not Allowed"}` | 框架默认·未验证。GET 路由自动带 HEAD（框架默认·未验证） |
| 批量单台失败 | HTTP 200 + `results[]` 内 `{"id","ip","ok":false,"error":...}` | 批量端点统一语义，见 §1 各行；缺失 id 的处置是 bug，见 F-11 |

### 0.4 CORS

`BMALLOWORIGINS` 逗号分隔，默认空（同源，无 CORS 头）；含 `*` 启动即抛错（`main.py:354-373`）。`allow_credentials=true`，`allow_methods=[GET,POST,DELETE]`，`allow_headers=[Authorization,Content-Type,X-CSRF-Token]`。CORS 中间件在鉴权外层，401 也带 CORS 头（`main.py:415-421`）。预检 `OPTIONS` 不经鉴权。

### 0.5 共享响应结构

**Device 对象**（`_device_to_dict`，`backend/main.py:548-566`），字段全集：

```json
{"id":1,"devId":"","alias":"","grp":"auto","ip":"192.168.1.10","mac":"",
 "status":"online|unknown|...","lastSeen":0,"created":"YYYY-MM-DD HH:MM:SS",
 "firmwareVersion":"",
 "sims":{"sim1":{"number":"","operator":"","signal":0,"label":"<number|operator|SIM>"},
         "sim2":{...同上}},
 "wifiName":"","wifiDbm":""}
```

- `grp` 空时回填 `"auto"`；`status` 空时 `"unknown"`；列表场景 `wifiName/wifiDbm` 恒为 `""`（仅详情实时填充）。
- **不返回** `user/passwd/token`（设备凭据不出 API）——契约红线，Rust 版保持。

**分页信封**：`{"items":[...],"total":N,"page":1,"page_size":500,"pages":N}`，`total=0` 时 `pages=0`；设备列表额外带 `online_count/offline_count`（过滤后口径）。

**批量 results 单项**（各端点细节见 §1）：恒含 `id,ip,ok`；失败多 `error`，部分端点多 `status`（设备 HTTP 状态码）/`changed`/`hasUpdate` 等。

### 0.6 设备侧协议（出站，非本服务 API，但属契约）

全部出站请求先过 SSRF 白名单（§2.5），禁重定向（`backend/http_client.py:24-29`），Digest 认证，识别设备靠 `GET http://{ip}/mgr` 返回 401 + `WWW-Authenticate: Digest realm="asyncesp"`（`backend/device_client.py:46-72`，重试 `BMSCANRETRIES` 次、间隔 `BMSCANRETRYSLEEPMS`）。各端点打到设备的路径/参数在 §1「设备侧」列注明；表单体有手拼未 URL 编码的怪癖（`device_client.py:78-86,273`），Rust 版须逐字复刻、真机验证（报告 §5.4 难点一）。

---

## 1. 全部路由表（32 条）

> 鉴权列：`公开`=免 token；`token`=需有效 token（cookie 或 Bearer）；`cookie 时 CSRF`=cookie 鉴权且写方法需 `X-CSRF-Token`（§0.2）。请求字段标注必填/默认；未标注默认即必填。响应只列成功形状，错误按 §0.3 + 本行「错误」列。

### 1.1 静态与根

| # | 方法 路径 | 鉴权/CSRF | 请求 | 响应 / 错误 | 入口 |
|---|---|---|---|---|---|
| 1 | `GET /` | 公开 | — | 200 返回 `BMSTATIC/index.html` 文件（`text/html`）；文件不存在 `404 {"detail":"UI not built"}`。无缓存头（F-05 顺带修） | `backend/main.py:519-524` |
| 2 | `GET/HEAD /static/{path}` | 公开（任意方法免鉴权，非 GET/HEAD 由静态服务 405，框架默认·未验证） | 路径即文件相对路径 | 200 文件内容，Content-Type 按扩展名；不存在 404。**无 SPA fallback**：刷新 `/static/dashboard` 404（bug，F-05）。前端 `base:'/static/'`、路由 history base `/static/`（`frontend/vite.config.js:6`、`frontend/src/router/index.js:34`），构建产物落 `BMSTATIC` | `backend/main.py:515-516` |

### 1.2 鉴权（auth）

| # | 方法 路径 | 鉴权/CSRF | 请求 | 响应 / 错误 | 入口 |
|---|---|---|---|---|---|
| 3 | `POST /api/login` | 公开，无 CSRF | JSON body：`username`（strip 后比对，缺省 `""`）、`password`（不 strip，缺省 `""`）。非 JSON/非对象 → `400 {"detail":"请求体格式错误"}`。非字符串类型（如数字）会抛错 500（bug，F-13） | 成功 200 `{"ok":true,"username":"<原样回显>","expiresIn":<BMTOKENTTL>}` + 两个 `Set-Cookie`（§2.1）；**body 不回 token**。凭据错 `401 {"detail":"用户名或密码错误"}`；限流 `429`（文案见 §2.4） | `backend/routes/auth.py:83-127` |
| 4 | `GET /api/me` | token | — | 200 `{"ok":true,"username":"...","expiresIn":<剩余秒，≥0>}`。中间件已先验 token+exp，handler 内 `401 {"detail":"未登录"}` 实际只在竞态下可达 | `backend/routes/auth.py:130-140` |
| 5 | `POST /api/logout` | token + cookie 时 CSRF（**不在公开名单**：无/过期 token 时中间件先 401，handler 的容错清 cookie 不可达，bug 见 F-14） | 无 body | 200 `{"ok":true}` + 清除两个 cookie（`Max-Age=0`，`Path=/`）；服务端删 token 行、记审计 | `backend/routes/auth.py:143-151` |
| 6 | `GET /api/health` | 公开 | — | DB 正常 200 `{"status":"ok","db":"ok","version":"5.1.1","message":"Board LAN Hub API is running"}`；DB 异常 503 `{"status":"degraded","db":"error","version":"5.1.1","message":...,"db_error":"<异常类名>"}`。版本写死 5.1，与设置页 v5.2.0 不一致（F-24） | `backend/routes/auth.py:154-176` |

### 1.3 设备查询与 CRUD（devices）

| # | 方法 路径 | 鉴权/CSRF | 请求 | 响应 / 错误 | 入口 |
|---|---|---|---|---|---|
| 7 | `GET /api/devices` | token | query：`page`=1（≥1）、`page_size`=500（1–1000）、`q`=""（≤128 字符）、`group`=""（≤64）。越界 422。`q` 对 ip/mac/devId/alias/sim1number/sim2number/sim1operator/sim2operator 做不区分大小写 LIKE（`%/_/\` 已转义）；`group` 非空且 ≠`all` 时精确匹配 `grp`。排序 `created DESC, id DESC`。纯 DB 读，不探测设备 | 200 分页信封 + `online_count/offline_count`（过滤后、分页前口径），`items` 为 Device 对象。`status` 只置 online 永不 offline（bug，F-03） | `backend/routes/devices.py:248-270`；过滤 `backend/main.py:754-775` |
| 8 | `GET /api/devices/groups` | token | — | 200 `{"items":["auto",...]}`，DB 中非空 `grp` 去重升序；不含合成项 `all`（前端自加） | `backend/routes/devices.py:273-282` |
| 9 | `GET /api/numbers` | token | query 同 #7（`page/page_size/q/group`）。每台设备 sim1/sim2 号码非空各出一行；`group` 先过滤；`q` 在内存中匹配 number/operator/deviceName（**不含 ip/alias**，与前端占位符「搜索号码/设备/IP...」不符，F-20） | 200 分页信封（无 online/offline），`items[]={"deviceId","deviceName":"<devId 或 ip>","ip","grp","number","operator","slot":1\|2}` | `backend/routes/devices.py:285-311`；`backend/main.py:652-666` |
| 10 | `GET /api/devices/{devid}/detail` | token | 路径 `devid` int（非 int 422） | 200 `{"device":{Device 对象 + "sim1number","sim1operator","sim1signal","sim2number","sim2operator","sim2signal"，wifiName/wifiDbm 实时从设备拉取（拉不到为 ""）},"forwardconfig":{},"wifilist":[]}`。后两字段硬编码 stub（F-18）；实时数据不回写 DB（F-03）。设备不存在 `404 {"detail":"Device not found"}`。设备侧：`POST /mgr?a=getHtmlData_index` 取 `WIFI_NAME/WIFI_DBM`（连同其余 10 个 key 一并请求但只用这两个） | `backend/routes/devices.py:314-329` |
| 11 | `POST /api/devices/{devid}/alias` | token + cookie 时 CSRF | body `{"alias": str}`，strip 后 ≤24 字符，否则 `400 {"detail":"alias too long"}`；可设空串 | 200 `{"ok":true}`；不存在 404 `Device not found`。无审计 | `backend/routes/devices.py:332-342` |
| 12 | `POST /api/devices/{devid}/group` | token + cookie 时 CSRF | body `{"group": str}`，strip 后为空回填 `"auto"`；无长度校验（DB 列 64，超长行为未验证） | 200 `{"ok":true}`；不存在 404。无审计 | `backend/routes/devices.py:345-353` |
| 13 | `DELETE /api/devices/{dev_id}` | token + cookie 时 CSRF | 路径 int | 200 `{"ok":true}`；不存在 404 `Device not found`。无审计 | `backend/routes/devices.py:356-363` |
| 14 | `POST /api/devices/batch/delete` | token + cookie 时 CSRF | body `{"device_ids":[int]}`，空数组 `400 {"detail":"device_ids required"}`；**无数量上限**（超大 IN 可撞 SQLite 变量上限，F-11） | 200 `{"ok":true,"deleted":<实际删除数>}`；不存在的 id 静默不计（F-11）。无审计 | `backend/routes/devices.py:366-376` |

### 1.4 短信 / 拨号

| # | 方法 路径 | 鉴权/CSRF | 请求 | 响应 / 错误 | 入口 |
|---|---|---|---|---|---|
| 15 | `POST /api/sms/send-direct` | token + cookie 时 CSRF | body：`deviceId` int、`phone` str（`^\+?[0-9]{5,15}$`，strip）、`content` str（strip 后非空、≤`BMSMSMAXLEN` 默认 500 字）、`slot` int ∈{1,2} 否则 `400 {"detail":"slot must be 1 or 2"}`；phone/content 校验失败 422（Pydantic validator）。限流：每设备 `BMSMSRATELIMIT`=10 次/`BMSMSRATEPERIOD`=60s（计数含成功与失败尝试，校验通过后、查设备前扣减），超限 `429 {"detail":"发送过于频繁，请稍后再试（剩余N次/分钟）"}`（N 实际恒为 0，文案误导，F-15）。设备不存在 `404 {"detail":"设备不存在"}`；IP 不在白名单 `400 {"detail":"设备 IP 不在允许的内网范围内"}`；设备 Digest 认证失败 `400 {"detail":"设备认证失败"}` | 成功 200 `{"ok":true}`（判据：设备 HTTP 200 且 JSON `success===true`）。**失败也 200**：`{"ok":false,"error":"设备返回发送失败"\|"设备返回异常"\|"设备通信失败 (HTTP <码>)"\|"短信发送失败，请稍后重试"}`（假成功根源，F-01）。无幂等，超时重试可重复发送。设备侧：先 Digest 探测，再 `GET /mgr?a=sendsms&sid=<slot>&phone=<>&content=<>`（内容走 query），超时 `BMHTTPTIMEOUT+3`s | `backend/routes/devices.py:103-126,381-422` |
| 16 | `POST /api/tel/dial` | token + cookie 时 CSRF | body：`deviceId` int、`slot` ∈{1,2}、`phone`（同 #15 正则）、`tts`=""、`duration`=175、`tts_times`=2、`tts_pause`=1、`after_action`=1（后四者无上限校验；下发时 duration 钳制 ≥10，tts_times/tts_pause 钳制 ≥0）。限流每设备 `BMDIALRATELIMIT`=5/60s，超限 `429 {"detail":"拨号过于频繁，请稍后再试"}`。设备不存在 404 `设备不存在`；白名单 400 同 #15。取设备 token 在 try 外，认证/取 token 失败抛 `400 {"detail":"Device authentication failed"\|"Failed to fetch token"}`（英文文案）或直达 500（F-12） | 成功 200 `{"ok":true,"resp":<设备 JSON 原样>}`（判据：HTTP 200 且 `code` 缺省 0 或 ==0）。**失败也 200** `{"ok":false,"error":"设备返回拨号失败"\|"拨号失败，请稍后重试"}`（F-01）。设备侧：`GET /ctrl?token=<设备token>&cmd=teldial&p1=<slot>&p2=<phone>&p3=<duration>&p4=<tts>&p5=<tts_times>&p6=<tts_pause>&p7=<after_action>`，超时 `int(BMHTTPTIMEOUT)+8`s；设备 token 缓存于 DB `devices.token` 永不失效（F-12） | `backend/routes/devices.py:129-146,425-463`；token `backend/device_client.py:250-285` |

### 1.5 批量 WiFi / SIM / 转发（批量语义：HTTP 200 + results 逐台 ok）

批量共同点：`device_ids` 空 → `400 {"detail":"device_ids required"}`；超过上限 → 400（WiFi/SIM/转发上限 `BMBATCHMAX`=128，文案 `单次批量操作不得超过 128 台`；配置/OTA 上限 `BMOTABATCHMAX`=64，见 §1.6/1.7）。**不存在的 id 静默消失、results 计数缩水、顺序不保证与请求一致**（DB 查询序，F-11）。单台失败不影响其余，`error` 为中文泛化文案或白名单 400 的 detail。成功判据普遍只看设备 HTTP 200、不看业务码（F-02）。

| # | 方法 路径 | 鉴权/CSRF | 请求 | 响应 / 错误 | 入口 |
|---|---|---|---|---|---|
| 17 | `POST /api/devices/batch/wifi/preview` | token + cookie 时 CSRF | body `{"device_ids":[int],"ssid":str,"pwd":str}`（ssid/pwd 无校验，preview 不用 pwd） | 200 `{"results":[{"id","ip","alias","grp","current_wifi":"<当前 SSID 或 (未知)>","new_wifi":"<请求 ssid>","status":"preview"}],"preview":true}`；查不到任何设备 `{"results":[],"preview":true}`。读当前 WiFi 失败静默 `(未知)`。设备侧：`POST /mgr?a=getHtmlData_index` 取 `WIFI_NAME` | `backend/routes/devices.py:161-164,500-523` |
| 18 | `POST /api/devices/batch/wifi` | token + cookie 时 CSRF | body 同 #17 | 200 `{"results":[{"id","ip","ok":bool,("error")}]}`；`ok` = 先 Digest 探测通过且设备 HTTP 200。无审计。设备侧：`GET /ap?a=apadd&ssid=<>&pwd=<>`，超时 `+5`s | `backend/routes/devices.py:477-497,526-535` |
| 19 | `POST /api/devices/batch/sim` | token + cookie 时 CSRF | body `{"device_ids":[int],"sim1":"" ,"sim2":""}`，号码无格式校验 | 200 `{"results":[{"id","ip","ok",("error":"SIM配置失败")}]}`；`ok` 台的 sim1/sim2 立即回写 DB（与设备实际可能不一致，F-02）。**无前端调用方**（§6）。设备侧：`POST /mgr?a=updatePhnum`，form `sim1Phnum/sim2Phnum`，不做 Digest 预探测 | `backend/routes/devices.py:172-175,538-577` |
| 20 | `POST /api/devices/{devid}/sim` | token + cookie 时 CSRF | body `{"sim1":"","sim2":""}`，无校验。注意路由顺序：声明在 batch/sim 之后防 `batch` 被 int 参数吞（`devices.py:580-582`），Rust 版路由须保证字面量优先 | 设备 HTTP 200 → 回写 DB 并 200 `{"ok":true}`；非 200 → **200 `{"ok":false,"status":<设备HTTP码>}`**；异常 → 200 `{"ok":false,"error":"SIM配置失败，请稍后重试"}`（F-01）。设备不存在 404 `Device not found`；白名单 400。设备侧同 #19 | `backend/routes/devices.py:167-169,583-610` |
| 21 | `POST /api/devices/batch/enhanced-forward` | token + cookie 时 CSRF | body：`device_ids`、`forward_method` str（必填），其余 30 个可选 str 默认 `""`：`forwardUrl,notifyUrl,deviceKey0,deviceKey1,deviceKey2,smtpProvider,smtpServer,smtpPort,smtpAccount,smtpPassword,smtpFromEmail,smtpToEmail,smtpEncryption,webhookUrl1,webhookUrl2,webhookUrl3,signKey1,signKey2,signKey3,sc3ApiUrl,sctSendKey,PPToken,PPChannel,PPWebhook,PPFriends,PPGroupId,WPappToken,WPUID,WPTopicId,lyApiUrl`（模型共 32 字段）。method/URL 无校验。**无前端调用方** | 200 `{"results":[{"id","ip","ok","status":<设备HTTP码>}]}`（认证失败项无 status、带 error）。method→form 映射：`0`→仅 method；`1/2`→`BARK_DEVICE_KEY0..2`；`8`→`SMTP_*` 八字段；`10/11/16`→`WDF_CWH_URL1..3`；`13`→同上+`WDF_SIGN_KEY1..3`；`21`→`SCT_SEND_KEY`；`22`→`SC3_URL`；`30`→`PPToken/PPChannel/PPWebhook/PPFriends/PPGroupId`；`35`→`WPappToken/WPUID/WPTopicId`；`90`→`LYWEB_API_URL`；其余（含 `99`）→`forwardUrl/notifyUrl`。设备侧：Digest 预探测后 `POST /saveForwardConfig` form | `backend/routes/devices.py:207-239,613-668` |
| 22 | `POST /api/devices/batch/forward` | token + cookie 时 CSRF | body `{"device_ids":[int],"forwardUrl":"","notifyUrl":""}` | 同 #21，内部等价 `forward_method="99"`（`FORWARD_METHOD_BASIC`，`backend/config.py:72`）。**无前端调用方** | `backend/routes/devices.py:201-204,671-683` |

### 1.6 批量配置（读 / 正则预览 / 写 / 预设）

共同点：`device_ids` 空 400 `device_ids required`；上限借用 `BMOTABATCHMAX`=64，超限 `400 {"detail":"单次批量配置不得超过 64 台"}`（`BMCONFIGBATCHMAX` 失效，§3.3）。正则校验：pattern 空 `400 正则表达式不能为空`、>10000 字符 `400 正则表达式过长`、replacement >`BMCONFIGMAXCHARS`(524288) `400 替换内容过长`。用户正则由 PyPI `regex` 库执行，flags 仅 `i/m/s`（其它字符使单台 `ok:false,error:"正则表达式或标志位无效"`），超时 `BMUSERREGEXTIMEOUT`=1.0s。**支持环视/反向引用**（前端占位符示例即含 `(?=...)`，`frontend/src/components/ConfigModal.vue:67`），Rust `regex` crate 不支持——兼容垫片/明确报错为阶段 0 待定项（报告 §5.4 难点二），不得静默改义。替换语法为 Python 式（`\1`、`\g<name>`），与 Rust `$1` 不同，转换规则待定并须公告。
写入保护（`backend/routes/config.py:118-131`）：替换后主配置 JSON 无效 / 模板分隔符 `~~--==~~--==` 丢失 / 结果为 `{}` 或空 / 主配置缺 `wps`、`uip` 键 → 单台 `ok:false` 阻止写入；写后回读校验，失败尝试写回原配置（回滚结果不检查，F-19）。设备侧：读 `POST /mgr?a=getHtmlData_propfMgr` 取 `PROPF`；写 `POST /mgr?a=updateProf` form `hiddenWifi=1,hiddenAdminPwd=1,hiddenUserPwd=1,propf=<全文>`。

| # | 方法 路径 | 鉴权/CSRF | 请求 | 响应 / 错误 | 入口 |
|---|---|---|---|---|---|
| 23 | `POST /api/devices/batch/config/read` | token + cookie 时 CSRF | body `{"device_ids":[int]}` | 200 `{"configs":[{"id","ip","ok":true,"config":"<配置全文，含密钥>"} \| {"id","ip","ok":false,"error":"读取配置失败"}]}`。全文返回浏览器属既有行为，Rust 版保持但须知情（报告 §1.1） | `backend/routes/config.py:58-59,223-236,337-344` |
| 24 | `POST /api/devices/batch/config/preview` | token + cookie 时 CSRF | body `{"device_ids","pattern","replacement":"","flags":""}` | 200 `{"previews":[{"id","ip","ok":true,"original","replaced","changed":bool} \| {"id","ip","ok":false,"error":...}]}`。只读不写 | `backend/routes/config.py:62-66,239-250,347-355` |
| 25 | `POST /api/devices/batch/config/preset/preview` | token + cookie 时 CSRF | body `{"device_ids","preset":"clean_message_templates"}`，唯一预设；未知 preset 单台 `ok:false,error:"未知配置预设"`；主配置 JSON 无效 `error:"主配置 JSON 无效，不能应用预设"` | 200 `{"previews":[...]}` 同 #24。预设模板全文在 `backend/routes/config.py:134-211`，Rust 版须逐字复制（消息模板 502/603/695/501/209/205/204/102/101/100 共 10 段），本清单不转录以防抄错 | `backend/routes/config.py:76-78,214-218,253-266,358-365` |
| 26 | `POST /api/devices/batch/config/write` | token + cookie 时 CSRF | body 同 #24 | 200 `{"results":[{"id","ip","ok":true,"changed":bool} \| {"id","ip","ok":false,"error":...}]}`；无变更台 `ok:true,changed:false` 不写设备。审计 `batch_config_write` + 单台 `config_write` | `backend/routes/config.py:69-73,269-290,368-377` |
| 27 | `POST /api/devices/batch/config/preset/write` | token + cookie 时 CSRF | body 同 #25 | 200 `{"results":[...]}` 同 #26。审计 `batch_config_preset_write` + 单台 `config_preset_write` | `backend/routes/config.py:293-314,380-388` |

### 1.7 OTA

共同点：`device_ids` 空 400；上限 `BMOTABATCHMAX`=64，超限 `400 {"detail":"单次 OTA 批量不得超过 64 台"}`；限流按**客户端 IP**（注释称 per user，实际 `ota:{client_ip}`，`devices.py:693`）`BMOTARATELIMIT`=4/`BMOTARATEPERIOD`=60s，超限 `429 {"detail":"OTA 操作过于频繁，请稍后再试"}`。不存在的 id 先过滤静默消失（F-11）。设备侧：`GET /ota?a=chkNewVer`（Digest，超时 `BMHTTPTIMEOUT`），响应字段 `curVer/newVer/hasUpdate`；升级 `GET /ota?a=updOtaOnline`。

| # | 方法 路径 | 鉴权/CSRF | 请求 | 响应 / 错误 | 入口 |
|---|---|---|---|---|---|
| 28 | `POST /api/devices/batch/ota/check` | token + cookie 时 CSRF | body `{"device_ids":[int]}` | 200 `{"results":[{"id","ip","ok":true,"hasUpdate":bool,"currentVer","newVer"} \| {"id","ip","ok":false,"error":<异常字符串原样或白名单detail>}]}`。`hasUpdate` = 设备 `hasUpdate` 或（newVer 非空且 ≠curVer，字符串比较）；curVer 非空时回写 DB `firmware_version`。error 透传 `str(exc)` 可能含内部细节（F-25） | `backend/routes/devices.py:242-243,688-705`；`backend/device_client.py:168-210` |
| 29 | `POST /api/devices/batch/ota/upgrade` | token + cookie 时 CSRF | body 同 #28 | 先逐台 chkNewVer：无新版单台 `{"ok":false,"error":"已是最新版本"}`；有新版发 updOtaOnline，`ok`=设备 HTTP 200，带 `newVer`。无进度/结果轮询，设备重启超时误报失败（F-02）。审计 `ota_upgrade`（含 IP 列表） | `backend/routes/devices.py:708-716`；`backend/device_client.py:213-246` |

### 1.8 扫描

| # | 方法 路径 | 鉴权/CSRF | 请求 | 响应 / 错误 | 入口 |
|---|---|---|---|---|---|
| 30 | `POST /api/scan/start` | token + cookie 时 CSRF | body 全部可选：`cidr`（null/缺省→自动猜本机网段，猜不到回退 `192.168.1.0/24`）、`group`（null→入库 grp 保持/默认 auto）、`user`=""、`password`=""（空→写死默认 `admin/admin`，**不读 BMDEVUSER/BMDEVPASS**，F-04）。cidr 非法或非 IPv4 → `400 {"detail":"无效的网段: <异常>"}`。无 CIDR 私有性/大小校验、无并发上限/限流/取消（F-16） | 200 `{"ok":true,"scanId":"<12位hex>"}`，后台异步执行：ping 预热（≤1024 主机、8s 截止）→ARP 表→TCP 80 探测（`BMTCPTIMEOUT`=0.3s）→Digest 验证（realm=asyncesp）→upsert 入库。**探测用传入凭据、落库写死 admin/admin**（bug，F-04）。状态存进程内存，v4/v6 双进程互不可见（单进程化后自然消失） | `backend/routes/scan.py:68-72,153-278` |
| 31 | `GET /api/scan/status/{scan_id}` | token | 路径 scanId | 200 `{"status":"pending\|scanning\|saving\|done\|error","progress":"<中文进度文案>","found":N,"scanned":N,"total_ips":N,"cidr":"...","devices":[{"ip","devId"}]}`。`scanned` 实为「80 端口开放数」非已扫描数（F-16）；`status` 在保存前先置 done 再转 saving，前端可能提前收尾（F-16）；部分入库失败 status=error 且 progress 含成功/失败计数与前 3 条失败原因。任务不存在/已过期（完成后保留 `BMSCANTTL`=3600s）→ `404 {"detail":"扫描任务不存在"}` | `backend/routes/scan.py:75-143,281-288` |

### 1.9 Metrics（条件）

| # | 方法 路径 | 鉴权/CSRF | 请求 | 响应 / 错误 | 入口 |
|---|---|---|---|---|---|
| 32 | `GET /metrics`（方法为 instrumentator 默认·未验证） | **不走登录 token**；须 `Authorization: Bearer <BMMETRICS_TOKEN>`，常量时间比较。缺失 `401 {"detail":"metrics token required"}`，错误 `401 {"detail":"metrics token invalid"}`。未设 `BMMETRICS_TOKEN` 时路由不注册，未登录 401（中间件）、已登录 404 | — | 200 Prometheus 文本。指标：instrumentator 默认 `http_request_duration_seconds`/`http_requests_total`（状态码分组、忽略未模板化路径、排除 /metrics 与 /api/health）+ 自定义 `bm_devices_total`、`bm_devices_online`（每次抓取同步查 DB 刷新）、`bm_login_failures_total{reason="bad_credentials\|rate_limited_ip\|rate_limited_user"}`。Rust 版指标名保持，label/直方图桶与 Python 版不天然一致，面板需核对（未验证） | `backend/main.py:436-501` |


---

## 2. 鉴权 / session / CSRF 细节

### 2.1 Cookie

登录成功下发两个 cookie（`backend/main.py:218-236`，`backend/config.py:41-47`）：

| Cookie | 默认名（env 可改） | 值 | 属性 |
|---|---|---|---|
| 鉴权 | `board_mgr_auth`（`BMAUTHCOOKIE`） | session token 明文 | `HttpOnly; Path=/; Max-Age=BMTOKENTTL; SameSite=<BMCOOKIESAMESITE 默认 lax>; Secure 仅 BMCOOKIESECURE 真值时` |
| CSRF | `board_mgr_csrf`（`BMCSRFCOOKIE`） | CSRF 派生值（§2.3） | 同上但**非 HttpOnly**（JS 读取后回填请求头） |

- 无 `Domain`、`Expires`（用 Max-Age）。登出以 `Max-Age=0; Path=/` 清除（不带 SameSite/Secure 属性，`main.py:239-241`，浏览器匹配行为未验证）。
- 前端把 CSRF cookie 名写死 `board_mgr_csrf`（`frontend/src/api/client.js:15`）：改 `BMCSRFCOOKIE` 前端即失效（§6）。
- `BMCOOKIESAMESITE` 非法值回退 `lax`；`none` 且未开 Secure 时启动抛错（`backend/security.py:306-310`）。

### 2.2 Token 存储与过期

- 生成：`secrets.token_urlsafe(32)`（43 字符左右，`backend/db.py:195-199`）。
- 存储：SQLite `auth_tokens(token 主键明文, username, exp)`（`db.py:94-98`），双进程共享；**明文落库**（F-23）。设备密码、设备 token 同样明文在 `devices` 表。
- 过期：`exp = 签发时刻 + BMTOKENTTL`（默认 7200s=2h）；**无滑动续期**，活跃用户到点也被踢。校验在中间件：过期删行并 401。后台每 60s 清过期 token（`main.py:308-322`）。
- 多会话：每次登录签发新 token，旧 token 不失效（无单会话限制）；登出只删当前 token。
- 改密不吊销任何 token（且改密本身失效，§2.6/F-08）。

### 2.3 CSRF 派生与校验

- 派生（确定性，无独立存储）：`key = SHA256("board-mgr-csrf-v1::" + BMUIPASS)`，`csrf = HMAC-SHA256(key, token)` hex（`main.py:208-215`）。同一 token 恒得同一 CSRF；改 `BMUIPASS` 即轮换全部 CSRF（但旧 token 仍有效、旧 CSRF cookie 与新派生不匹配 → 写请求全 403 直至重新登录）。
- 校验：仅 cookie 鉴权 + 写方法，请求头 `X-CSRF-Token` 与派生值常量时间比较（`main.py:407-411`）。不校验 CSRF cookie 本身（双提交的「提交」只看 header）。
- 前端拦截器对非 GET/HEAD/OPTIONS 自动从 cookie 读值填头（`frontend/src/api/client.js:33-44`）；读不到则不填，服务端 403。

### 2.4 登录限流

双维度、只计失败、SQLite 共享（`main.py:124-133`，`backend/ratelimit.py:31-63`，`db.py:203-255`）：

| 维度 | scope | 默认 | env |
|---|---|---|---|
| 客户端 IP | `login_ip` | 5 次失败 / 60s | `BMLOGINRATELIMIT` / `BMLOGINRATEPERIOD` |
| 用户名（小写，空用户名不计） | `login_user` | 10 次失败 / 600s | `BMLOGINUSERRATELIMIT` / `BMLOGINUSERRATEPERIOD` |

- 顺序：先查 IP 限流 → 再查用户限流 → 再验凭据；超限分别 `429 {"detail":"登录尝试过于频繁，请稍后再试"}` / `429 {"detail":"该账号登录尝试过于频繁，请稍后再试"}`，且超限请求本身不计数。
- 凭据失败：两维度各记 1 次，401。成功：只清用户维度计数，IP 计数保留。
- 客户端 IP：默认取连接对端；`BMTRUSTEDPROXYHOPS>0` 时按跳数取 `X-Forwarded-For`，无则 `X-Real-IP`（`backend/security.py:263-281`）。
- 缺陷：count 与 add 分属两事务并发可穿透；DB 异常时限流 fail-open 放行（`db.py:218-220`）。Rust 版修正见 F-15。
- 其它限流：短信/拨号按设备（§1.4）、OTA 按 IP（§1.7），同为滑动窗口落库；短信/拨号/OTA 为「尝试即计数」（allow 语义），与登录「只计失败」不同，Rust 版须分别对等。

### 2.5 SSRF 白名单（出站设备请求前置条件）

`is_device_ip_allowed`（`backend/security.py:141-173`）：IPv4 须为私有地址且非 loopback/link-local/multicast/unspecified/reserved，且落在本机网卡网段内（网段探测失败时**fail-open 放行**，F-17）；IPv6 仅查私有/ULA、无本机网段第二层。不合规抛 `400 {"detail":"设备 IP 不在允许的内网范围内"}`（批量中转为单台 error）。扫描的 ping/TCP 探测不走此白名单（F-16）。

### 2.6 默认口令与改密现状

- **默认口令可登录**：`BMUIPASS` 未设默认 `"admin"`（`backend/config.py:31`，与同文件注释「默认空」矛盾）；启动校验 `validate_startup_security` 对 `admin` 只打警告不拒绝，仅当口令为空串且未设 `BMINSECURE_DEFAULT_PASSWORD` 时拒绝启动（`backend/security.py:284-302`）。compose 默认 `${BMUIPASS:-admin}`（`docker-compose.yml:13`），install 回车即 admin（`install.sh:154-157`）。修复见 F-07。
- **无改密 API**：后端无任何设置/改密路由，前端设置页只有主题/快捷键说明/关于（`frontend/src/views/SettingsView.vue`）。README 称「建议首次登录后修改」无处可改。
- **`lvyou pass` 失效**：只改 `/etc/board-manager.conf` 的 `UIPASS`，不改 systemd unit 里的 `Environment=BMUIPASS=`，重启后旧密码继续有效却提示「密码已更新」（`scripts/lvyou:119-167` vs `systemd/board-manager-v4.service:13`）；旧 token 亦不吊销。修复见 F-08。
- 单共享账号：用户名 `BMUIUSER`（默认 admin）+ 口令 `BMUIPASS`，常量时间比较（`main.py:265-266`）；前端登录写死 `username:'admin'` 且只问密码（§6），改 `BMUIUSER` 即登不上（F-09）。
- 登录密码前端先 trim（`frontend/src/stores/auth.js:38`），含首尾空格的口令永远登不上（F-09）。

---

## 3. 配置 / env 清单

共 **48 个**环境变量名出现在代码/部署文件。数值型 env 用裸 `int()/float()` 解析：非法值启动即抛错崩溃，无范围校验（如负数、0 的后果未验证），Rust 版应给出明确启动错误（F-25）。真值判定统一 `{1,true,yes,on}`（不区分大小写、strip）。

### 3.1 生效的变量（后端读取）

| 变量 | 默认 | 用途 | 出处 |
|---|---|---|---|
| `BMDB` | `/opt/board-manager/data/data.db` | SQLite 路径（WAL、busy_timeout 5000） | `config.py:19` |
| `BMSTATIC` | `/opt/board-manager/static` | 前端构建产物目录，启动时 makedirs | `config.py:20` |
| `BMUIUSER` | `admin` | UI 登录用户名（前端写死 admin，改了登不上，F-09） | `config.py:25` |
| `BMUIPASS` | `admin`（危险默认，F-07） | UI 登录口令；同时是 CSRF 派生密钥材料 | `config.py:31` |
| `BMINSECURE_DEFAULT_PASSWORD` | 未设 | 真值时允许空口令启动（本地开发） | `security.py:291` |
| `BMTOKENTTL` | `7200` | token 与 cookie 有效期（秒） | `config.py:33` |
| `BMAUTHCOOKIE` | `board_mgr_auth` | 鉴权 cookie 名 | `config.py:41` |
| `BMCSRFCOOKIE` | `board_mgr_csrf` | CSRF cookie 名（前端写死，改名失效） | `config.py:42` |
| `BMCOOKIESECURE` | 关 | cookie Secure 属性 | `config.py:44` |
| `BMCOOKIESAMESITE` | `lax` | lax/strict/none，非法回退 lax；none 须配 Secure | `config.py:45-47` |
| `BMALLOWORIGINS` | 空 | CORS 允许源（逗号分隔，禁 `*`） | `main.py:355` |
| `BMMETRICS_TOKEN` | 未设 | 非空才注册 /metrics 并作其 Bearer token | `main.py:437` |
| `BMDEBUG` | 关 | 真值时日志 DEBUG | `main.py:107` |
| `BMHTTPTIMEOUT` | `5.0` | 设备 HTTP 基础超时（秒），各端点在此上 +3/+5/+8/+10 | `config.py:50` |
| `BMSCANCONCURRENCY` | `64` | 名为扫描并发，实际是 httpx 连接池上限 + 共享线程池大小（下限 32） | `config.py:51`；`http_client.py:27,44` |
| `BMTCPTIMEOUT` | `0.3` | 扫描 TCP 80 探测超时（秒） | `config.py:53` |
| `BMCIDRFALLBACKLIMIT` | `1024` | 单次扫描 IP 数量上限（ARP+枚举合并后截断） | `config.py:54` |
| `BMSCANRETRIES` | `3` | 设备 Digest 探测重试次数（含认证失败也重试） | `config.py:55` |
| `BMSCANRETRYSLEEPMS` | `300` | 探测重试间隔（毫秒） | `config.py:56` |
| `BMSCANTTL` | `3600` | 扫描任务完成后保留秒数 | `config.py:57` |
| `BMTRUSTEDPROXYHOPS` | `0` | >0 时信任 X-Forwarded-For 的跳数 | `config.py:59` |
| `BMLOCALNETSCACHETTL` | `60` | 本机网段缓存秒数（SSRF 白名单） | `config.py:60` |
| `BMOTABATCHMAX` | `64` | OTA 批量上限，**同时被批量配置借用** | `config.py:63` |
| `BMBATCHMAX` | `128` | WiFi/SIM/转发批量上限（批量删除不受限） | `config.py:66` |
| `BMCONFIGMAXCHARS` | `524288` | 配置正则 replacement 长度上限 | `config.py:67` |
| `BMUSERREGEXTIMEOUT` | `1.0` | 用户正则单次执行超时（秒） | `routes/config.py:85` |
| `BMSMSMAXLEN` | `500` | 短信内容长度上限（字符） | `config.py:68` |
| `BMSMSRATELIMIT` / `BMSMSRATEPERIOD` | `10` / `60` | 短信限流（次/秒，每设备） | `main.py:117` |
| `BMDIALRATELIMIT` / `BMDIALRATEPERIOD` | `5` / `60` | 拨号限流（每设备） | `main.py:118` |
| `BMLOGINRATELIMIT` / `BMLOGINRATEPERIOD` | `5` / `60` | 登录 IP 限流（只计失败） | `main.py:124-128` |
| `BMLOGINUSERRATELIMIT` / `BMLOGINUSERRATEPERIOD` | `10` / `600` | 登录用户限流（只计失败） | `main.py:129-133` |
| `BMOTARATELIMIT` / `BMOTARATEPERIOD` | `4` / `60` | OTA 限流（每客户端 IP） | `main.py:135` |
| `BMSTALEDEVICETTL` | `604800`（7 天） | `__stale_` 幽灵设备行清理阈值 | `main.py:284` |
| `BMAUDITLOGFILE` | `<BMDB 所在目录>/audit.log` | 审计 JSON 日志文件 | `audit.py:25-26` |
| `BMAUDITLOGMAXBYTES` | `10485760` | 审计日志轮转大小 | `audit.py:27` |
| `BMAUDITLOGBACKUPCOUNT` | `5` | 审计日志保留份数 | `audit.py:28` |
| `BMAUDITLOGDISABLE` | 关 | 真值时只写 stdout 不写文件 | `audit.py:29` |
| `SERVER_PORT` | `8000`（Dockerfile/compose 注入；裸跑 uvicorn 时由启动命令决定） | 监听端口（entrypoint/start.sh 读取，后端代码不读） | `Dockerfile:106`；`docker-entrypoint.sh:14,18` |

### 3.2 解析但不生效（死配置）

| 变量 | 默认 | 现状 |
|---|---|---|
| `BMTCPCONCURRENCY` | `128` | `config.py:52` 定义后全仓无引用；TCP 探测挤共享线程池 |
| `BMPREWARMCONCURRENCY` | `64` | `config.py:58` 定义、`security.py:37` 导入但从未使用；预热挤共享线程池 |

Rust 版处置：要么真正接线（拆池后分别限流），要么删除并在发布说明标注；不得继续「写了不生效」（F-04 同类）。

### 3.3 完全失效（部署文件写了、后端从不读）

| 变量 | 出现处 | 现状 |
|---|---|---|
| `BMDEVUSER` / `BMDEVPASS` | `docker-compose.yml:14-15`、两份 systemd unit:10-11（由 install 的 `SCANUSER/SCANPASS` 渲染）、README 称「设备用户名/密码」 | 后端零引用；设备默认凭据写死 `DEFAULTUSER/DEFAULTPASS="admin"`（`config.py:23-24`）。改了以为生效、实际仍默认口令扫设备（F-04） |
| `BMCONFIGBATCHMAX` | `Dockerfile:100` | 后端零引用；批量配置上限实际是 `BMOTABATCHMAX` |

### 3.4 非 env 的部署配置（契约相关）

- `/etc/board-manager.conf`：shell 格式 `APPDIR/APIPORT/SCANUSER/SCANPASS/UIPASS`，被 install 与 `lvyou` 以 root `source` 执行（注入面，F-10）；0600 但先写后 chmod 有窗口（`install.sh:187-197`）。
- systemd unit：`Environment=BMUIPASS=<明文>` 等写在 unit 文件（默认 0644，本机任意用户可读 UI+设备密码）；双 unit 分别监听 `0.0.0.0` 与 `::` 同端口、共享同一 DB；`User=root` 零沙箱。
- 监听形态：原版双进程（v4+v6）共享 SQLite；Rust 版单进程双监听后，token/限流/扫描状态的跨进程语义自动简化，但 **DB schema 与 env 名保持兼容**以便回滚（报告 §5.3）。
- DB schema（3 表，`db.py:67-112`）：`devices(id,devId unique,grp,ip unique,mac unique,user,passwd,status,lastSeen,sim1number,sim1operator,sim1signal,sim2number,sim2operator,sim2signal,token,firmware_version,alias,created)`、`auth_tokens(token,username,exp)`、`rate_events(id,scope,rkey,ts)`。Rust 版直接接管现有 data.db，不做数据迁移（F-23 的 token 哈希除外，需公告重新登录）。

---

## 4. 修正语义清单（原版 bug 不是规格）

共 **25 项**。每项给出原版证据与 Rust 版修复后行为；凡改变 HTTP 状态码/字段形状的，标注兼容影响。未列入本节的行为一律与原版对等。

| # | 问题 | 原版证据 | Rust 版修复后行为 |
|---|---|---|---|
| F-01 | 短信/拨号/单台 SIM 假成功 | 后端失败返回 200+`ok:false`（`devices.py:408-422,455-463,600-610`），前端不查 `ok` 报成功并清空输入（`useMessaging.js:43-84`、`useDetail.js:41-46`） | 单台操作设备侧失败改 **502**，body `{"detail":"<原 error 文案>","ok":false,"error":"<同文案>"}`（detail 供前端现成展示，ok/error 兼容旧解析）；成功仍 200 `{"ok":true}`（拨号带 `resp`）。前端同时查 `ok`、失败保留输入。兼容影响：依赖「200+ok:false」的脚本需改判状态码，发布说明公告 |
| F-02 | 设备层假成功（只看 HTTP 200） | WiFi/SIM/转发/配置写/OTA 升级只看 200 不看业务码（`devices.py:492,551,653`、`device_client.py:161,240`）；批量 SIM 立即回写 DB；OTA 设备重启超时误报失败 | 统一解析设备业务码（`success`/`code`，字段以假设备/真机录制为准，未验证前不得猜）；无法解析标单台 `ok:false,error:"设备返回无法确认"`（unknown 不冒充成功）；SIM 仅确认成功才回写 DB；OTA 升级超时单台标 `error:"已下发，设备重启中，结果未确认"` 与明确失败区分。批量仍 HTTP 200+results |
| F-03 | 设备永不离线 | `status` 只在 upsert 置 online（`main.py:612`），全仓无 offline 写入；详情实时拉取不回写（`devices.py:326-329`）；在线数长期虚高 | 明确探测成功（扫描/detail 拉取成功）置 `online` 并更新 `lastSeen`；明确失败（detail 拉不到数据、单台操作设备不可达）置 `offline`；列表本身仍不主动探测（保持纯 DB 读）。`online_count` 随之可信。基于 lastSeen 的超时派生阈值未定，阶段 0 不发明，先做事件驱动 |
| F-04 | 扫描凭据落库写死 + 设备凭据 env 失效 | 探测用传入凭据、落库写死 `DEFAULTUSER/DEFAULTPASS`（`scan.py:231`）；`BMDEVUSER/BMDEVPASS` 后端零引用（§3.3） | 落库保存**实际探测成功的凭据**；`BMDEVUSER/BMDEVPASS` 真正接线为扫描默认凭据（请求未传时用 env，env 未设回退 admin 并在启动日志警告）；重扫已存在设备时不以默认凭据覆盖已保存的非默认凭据 |
| F-05 | 刷新/深链 404 + 被踢回登录 | 后端无 SPA fallback，`/static/dashboard` 404（`main.py:516-524`）；前端守卫同步读初值 false 的 authed、restore 在 View onMounted 才跑，localStorage `auth` 无人写（`router/index.js:44-53`） | 后端 SPA fallback：`/static/*` 无对应文件且为页面导航（无扩展名）时返回 index.html，静态资源缺失仍真 404；index 加 `Cache-Control: no-cache`，带 hash 资源 immutable。前端守卫改 async 三态 await restore（单飞），删 localStorage 死读。刷新保持登录与页面 |
| F-06 | 登录后提示全不可见 | NoticeBar/ToastContainer 全仓零引用，`App.vue:14-22` 只渲染 router-view；扫描进度/短信/删除/OTA 结果全静默 | App 根挂载一套 Notice/Toast（自动消失、aria-live），所有既有 setNotice 调用点可见；与 F-01 叠加后失败必须能被用户看到 |
| F-07 | 默认 admin/admin 可启动 | `config.py:31` 默认 admin、启动只警告（`security.py:291-296`）；compose `${BMUIPASS:-admin}`；install 回车即 admin | `BMUIPASS` 未设/为空/等于 `admin` 时**拒绝启动**，除非显式 `BMINSECURE_DEFAULT_PASSWORD=1`（保留本地开发例外并打醒目警告）；compose 改 `${BMUIPASS:?}` 必填；install 强制强口令或生成随机口令并只显示一次。兼容影响：现有默认口令部署升级后须先设口令才能启动，公告 |
| F-08 | 改密不生效 | 无改密 API；`lvyou pass` 只改 conf 不改 unit（`scripts/lvyou:119-167`），旧密码继续有效；旧 token 不吊销 | 改密路径单一事实源：口令只存 0600 EnvironmentFile（或 LoadCredential），unit 只引用不含明文；`lvyou pass` 改该文件并重启后新密码生效、旧密码失效；改密同时吊销全部 auth token（全员重新登录）。是否新增改密 API 属新功能，本轮不发明，待主人拍板 |
| F-09 | 用户名写死 + 密码 trim | 前端登录写死 `username:'admin'`（`endpoints.js:4`），改 `BMUIUSER` 登不上；密码 trim 首尾空格（`stores/auth.js:38`） | 登录页提供用户名输入（默认填 admin），后端 `BMUIUSER` 语义不变；密码不 trim（与后端不 strip 对齐）。二选一亦可：固定 admin 并删除 BMUIUSER——阶段 0 默认选前者，待确认 |
| F-10 | 密码特殊字符注入（可达 root 执行） | install 未转义 heredoc 写 conf 后 root `source`（`install.sh:189-195,112`）；`lvyou` awk 拼 `UIPASS="%s"`（`scripts/lvyou:147-152`）；sed 渲染 unit 含 `&/\|/换行` 可注入 unit 指令（`install.sh:261-267`）；`--ui-pass` 进 argv/历史 | 配置改非可执行格式并以解析器读取，永不 source；密码经 EnvironmentFile 传递，不经 sed/awk 字符串拼接；含任意特殊字符（引号、$、反引号、换行除外需明确拒绝或编码）的口令可安全设置；CLI 不接受明文密码参数（只走隐藏输入/文件）；`lvyou config` 输出打码 |
| F-11 | 批量部分失败语义缺失 | 不存在的 id 静默消失、计数缩水（各批量端点查 DB 后直接 map）；批量删除无上限（`devices.py:366-376`）；results 顺序为 DB 序 | 批量统一：请求 id 去重保序；不存在的 id 回填 `{"id":<id>,"ok":false,"error":"设备不存在"}`（无 ip 字段或 ip 为空，二选一在实现时定版并写测试）；批量删除加与 `BMBATCHMAX` 一致的上限并回 `deleted`+缺失数。兼容影响：results 长度变为恒等于去重后请求数 |
| F-12 | 拨号 token 永不刷新 + 异常 500 | 设备 token 缓存命中直用（`device_client.py:250-253`），设备改密后拨号永久失败；`ensure_device_token` 在 try 外（`devices.py:438`）异常直达 500/英文 400 | 拨号认证类失败时清缓存 token、重新取 token 重试一次；取 token 全程纳入错误处理，失败按 F-01 返回 502 中文文案，不再 500/英文 detail |
| F-13 | 登录请求类型可 500 | `username/password` 非字符串时 `.strip()/compare_digest` 抛错（`auth.py:93-94`） | 登录 body 强类型校验：非对象/字段非字符串/超长 → 400 `请求体格式错误`（保持既有文案），不 500 |
| F-14 | 登出/401 前端死循环与清不了 cookie | logout 不在公开名单，过期 token 时中间件 401、cookie 清不掉（`main.py:382`、`auth.py:143-151`）；401 拦截器调 logout、logout 本身 401 → 无限递归刷 POST（`stores/auth.js:24-33,70-76`）；401 后不跳登录页、残留陈旧数据 | 后端：`POST /api/logout` 对无/过期 token 亦返回 200 并清 cookie（仍校验 CSRF 当 cookie 存在时——实现定版）；前端：拦截器排除 login/logout/me、登出先置 authed=false 防重入、401 集中登出并跳登录页清敏感表单；restore 只认 `/api/me`，health 失败不销毁会话、区分 401 与断网 |
| F-15 | 限流竞态 / fail-open / 文案误导 | count 与 add 分属两事务（`db.py:203-232`）；DB 异常放行；短信 429 文案「剩余0次/分钟」恒误导（`devices.py:388-390`） | 限流计数原子化（单进程内存滑动窗口或单事务）；登录限流 DB/存储异常时 fail-closed（拒绝并 503 或 429，实现定版）；429 文案去掉假剩余数或给出真实重试秒数（可加 `Retry-After` 头，新增头不破兼容） |
| F-16 | 扫描无节制 + 进度语义假 | CIDR 不校验私有性/大小，ping+TCP 扫任意网段前 1024 IP 且不走白名单；无并发上限/限流；`scanned` 实为开 80 数（`scan.py:184`）；保存前先 done（`scan.py:208,224`） | CIDR 须为私有网段且与本机网段相交（或显式配置放行），超限 400；同一时刻只允许一个扫描（第二个 409，文案定版）；`scanned` 改为真实已探测数（或改名并同步前端，二选一）；状态机严格 `pending→scanning→saving→done/error`，done 只在入库后。取消扫描属新 API，待拍板，不默认发明 |
| F-17 | SSRF 白名单 fail-open / IPv6 更宽 | 本机网段探测失败放行（`security.py:161-163`）；IPv6 设备 URL 无方括号连不上、白名单无第二层（`device_client.py:48`） | 网段探测失败时 fail-closed 并在日志/健康检查暴露原因（或显式配置放行网段）；IPv6 设备要么完整支持（URL 方括号+本机网段校验+扫描），要么文档与校验明确「双栈仅 Web 访问、设备仅 IPv4」并拒绝 IPv6 设备入库——阶段 0 默认选后者（原版一致），待确认 |
| F-18 | 详情 stub 冒充数据 | `forwardconfig:{}`、`wifilist:[]` 硬编码（`devices.py:329`），前端未消费 | 不硬编码冒充：真机确认设备协议后实现，或移除两字段并同步前端类型。阶段 0 保留字段但在契约标注 stub，功能对等版前定版；不得用假数据填充 |
| F-19 | 配置回滚不检查 + 前端 mode 残留 | 写后校验失败尝试回滚但不查结果（`config.py:287,311`）；预览简洁模板后 configMode 不切回，预览与写入可不一致（`useConfigBatch.js:104-167`） | 回滚结果必须检查，失败时单台 error 明确区分「写入校验失败且回滚失败，需人工处理」；前端把 mode+参数+IDs+预览绑为不可变快照，只写 ok&&changed 的确认集 |
| F-20 | 号码页搜索与占位符不符 + 直达为空 | 后端 q 不含 ip/alias（`devices.py:296-302`），占位符称可搜 IP（`NumbersView.vue:16`）；号码页 onMounted 只 restore 不 refresh | 后端 numbers 搜索补 ip（及 alias，定版）；号码页进入即拉数据；双分页器去重 |
| F-21 | 快捷键吞输入 | 无可编辑判断：Space/r 只排除 INPUT 不排除 TEXTAREA，Delete 无焦点检查，无 IME 判断（`useKeyboardShortcuts.js:4-19`、`DashboardView.vue:218-223`）；短信框打不出空格/r，删字弹批量删除确认 | 统一过滤 input/textarea/select/contenteditable/弹窗打开/repeat/修饰键/IME 组字中；Delete 改组合键或去掉（定版）；设置页快捷键说明与实际一致（Esc 声称关弹窗须真支持或改文案） |
| F-22 | 确认集 ≠ 执行集 | OTA 按 hasUpdate 计数确认、却发全部 selected（`useOta.js:48-64`）；WiFi 可绕预览、改表单旧预览不失效、失败关弹窗丢明细（`useWifi.js:63-88`）；配置/OTA 部分失败关弹窗丢结果 | 只执行用户确认的集合；表单变更使预览失效；部分失败保留弹窗与逐台明细，不自动关闭 |
| F-23 | 凭据明文落库 | session token、设备密码、设备 token 全明文（`db.py:74-84,94-98`）；DB/audit 文件无权限收紧；cookie Secure 默认关 | session token 改存哈希（升级后旧会话失效、需重新登录，公告）；data 目录 0700、DB/audit 0600；设备密码因 Digest 协议需明文可用，加密存储为独立课题不捆绑本轮，但文件权限必须收紧；反代 TLS 部署文档强推 `BMCOOKIESECURE=1` |
| F-24 | 版本漂移 + 文档面暴露 | health/后端/package 5.1，设置页 v5.2.0，README/Docker 5.2（报告 §4）；`/docs`、`/openapi.json` 未关靠鉴权挡；health 公开 version/db_error | 版本单一事实源（构建注入），health 与前端同源；Rust 版默认不注册 /docs 等（404），如需保留须显式开关+鉴权；health 保留 status/db/version，db_error 只记日志不回显（兼容影响：依赖 db_error 的监控需改） |
| F-25 | 输入校验与错误回显 | WiFi/SIM/转发/分组/拨号/TTS 无上限校验；422 回显 WiFi/SMTP 密码；OTA error 透传 `str(exc)`（`device_client.py:195,244`）；请求体无大小上限；env 裸解析崩溃无明确信息 | 各字段补长度/格式上限（定版值写入 §1 对应行并加测试）；校验错误响应脱敏密码类字段；对外 error 只给泛化文案、细节进日志；请求体大小上限（定版，如 1MB，配置 replacement 上限除外需核算）；env 非法值启动报错指明变量名 |

---

## 5. 契约测试用例清单

分级：**阶段0**=无设备即可测（空 DB/种子 DB + HTTP 断言）；**假设备**=需假 ESP（Digest 服务端 + `/mgr`、`/ctrl`、`/ota`、`/ap`、`/saveForwardConfig` 可编程响应）；**真机**=协议怪癖只能真机/录制流量确认。§4 修正项的用例断言修复后行为，并在用例名标注 F 编号。每条用例默认前置：服务以测试 env 启动（强口令、临时 DB/静态目录），除注明外已登录（cookie+CSRF 与 Bearer 两通道各跑一遍写端点）。

### 5.1 全局 / 中间件

| 用例 | 前置 | 断言 | 分级 |
|---|---|---|---|
| `mw_unknown_path_unauth_401_then_404` | 无 token / 有 token | 未登录访问任意未知路径 401 `未登录或登录已失效`；登录后 404 | 阶段0 |
| `mw_public_paths` | 无 token | `/`、`/api/login`、`/api/health`、`/static/<已存在文件>` 不被 401 | 阶段0 |
| `mw_csrf_cookie_write_requires_header` | cookie 登录 | 无/错 `X-CSRF-Token` 写请求 403 `CSRF token 缺失或不匹配`；正确头放行；GET 无头放行 | 阶段0 |
| `mw_csrf_bearer_exempt` | Bearer token | 无 CSRF 头写请求放行 | 阶段0 |
| `mw_bearer_precedence_over_cookie` | Bearer 有效 + cookie 无效（及反之） | 以 Bearer 为准 | 阶段0 |
| `mw_expired_token_401_and_deleted` | 种子过期 token | 401 `登录已过期，请重新登录`，DB 行被删 | 阶段0 |
| `cors_preflight_and_401_headers` | `BMALLOWORIGINS` 设一源 | OPTIONS 预检放行；401 响应带 CORS 头；`*` 启动失败 | 阶段0 |
| `err_unhandled_500_ref` | 触发未处理异常的测试钩子/坏 DB | 500 `服务器内部错误 (ref: ...)`，不泄露堆栈 | 阶段0 |
| `validation_422_no_secret_echo`（F-25） | 批量 WiFi 传非法类型 pwd | 422 且响应不含密码明文 | 阶段0 |

### 5.2 静态与根（#1–2）

| 用例 | 前置 | 断言 | 分级 |
|---|---|---|---|
| `root_serves_index` | BMSTATIC 有 index.html | 200 HTML；缺失时 404 `UI not built` | 阶段0 |
| `static_asset_and_404` | 种子静态文件 | 已存在 200 且 Content-Type 正确；不存在 404 | 阶段0 |
| `spa_fallback_refresh`（F-05） | 同上 | GET `/static/dashboard`、`/static/numbers`、`/static/settings`、`/static/login` 返回 index；`/static/assets/missing.js` 真 404；index 带 no-cache | 阶段0 |

### 5.3 鉴权（#3–6）

| 用例 | 前置 | 断言 | 分级 |
|---|---|---|---|
| `login_ok_cookies_and_body` | 正确凭据 | 200 `{ok,username,expiresIn}` 无 token 字段；两 cookie 名/属性（HttpOnly 仅鉴权 cookie、Max-Age、SameSite、Path）正确 | 阶段0 |
| `login_bad_credentials_401` | 错密码/错用户 | 401 `用户名或密码错误`，不下发 cookie | 阶段0 |
| `login_malformed_body_400`（F-13） | 非 JSON、JSON 数组、username 数字 | 400 `请求体格式错误`，不 500 | 阶段0 |
| `login_ratelimit_ip_and_user` | 同 IP 连错 5 次 / 同用户连错 10 次 | 第 6/11 次 429 对应文案；成功登录清用户计数不清 IP；窗口过后恢复（用短 period env） | 阶段0 |
| `login_csrf_derivation_stable` | 登录两次同 token 场景/已知向量 | CSRF = HMAC 派生值与原版公式逐字一致（固定向量断言，保 cookie 兼容） | 阶段0 |
| `me_ok_and_remaining` | 登录后 | 200 username 正确，expiresIn ∈ (0,TTL] 且递减 | 阶段0 |
| `logout_deletes_token_clears_cookies` | 登录后登出 | 200，旧 token 再访问 401，响应清两 cookie | 阶段0 |
| `logout_expired_still_200`（F-14） | 过期/无 token 调 logout | 200 并清 cookie，不 401 | 阶段0 |
| `health_ok_and_degraded` | 正常 DB / DB 不可达 | 200 ok 形状 / 503 degraded 且不回显 db_error（F-24） | 阶段0 |
| `startup_refuses_default_password`（F-07） | BMUIPASS 未设/admin/空 | 拒绝启动并指明原因；`BMINSECURE_DEFAULT_PASSWORD=1` 时可启动且有警告；强口令正常 | 阶段0 |
| `password_change_effective_and_revokes`（F-08/F-10） | 部署脚本环境 | `lvyou pass` 后旧密码 401、新密码可登录、旧 token 全失效；含 `$"'\`&\|` 等特殊字符口令可设可登录且不执行注入 | 阶段0（脚本层） |

### 5.4 设备查询与 CRUD（#7–14）

| 用例 | 前置 | 断言 | 分级 |
|---|---|---|---|
| `devices_pagination_envelope` | 种子 3 台 | items/total/online/offline/page/page_size/pages 正确；page_size 越界 422；空库 pages=0 | 阶段0 |
| `devices_search_and_group_filter` | 种子多组多号码 | q 命中 ip/mac/devId/alias/号码/运营商、不区分大小写、LIKE 通配符按字面；group=all 不过滤、指定组精确 | 阶段0 |
| `devices_no_credentials_leak` | 种子含 user/passwd/token | 响应无 user/passwd/token 字段 | 阶段0 |
| `groups_sorted_distinct` | 种子 grp 含空/auto/自定义 | items 去重升序、无空串、无合成 all | 阶段0 |
| `numbers_rows_and_filter` | 种子双卡/单卡/无卡 | 每号码一行字段齐全 slot 正确；group 过滤；q 命中 number/operator/deviceName/ip（F-20）；分页正确 | 阶段0 |
| `detail_not_found_404` | 空库 | 404 `Device not found`；devid 非 int 422 | 阶段0 |
| `detail_wifi_live_and_status_writeback`（F-03/F-18） | 假设备返回 WIFI_NAME/DBM / 假设备不可达 | device.wifiName/wifiDbm 为实时值且 DB status/lastSeen 回写；不可达时 wifi 为空且 status=offline；forwardconfig/wifilist 按定版（实现或移除） | 假设备 |
| `alias_set_clear_too_long` | 种子 1 台 | 设置/清空 200 并落库；>24 字符 400 `alias too long`；不存在 404 | 阶段0 |
| `group_set_empty_becomes_auto` | 种子 1 台 | 空串→auto；自定义落库；不存在 404 | 阶段0 |
| `delete_and_batch_delete`（F-11） | 种子 3 台 | 单删 200/不存在 404；批删 deleted 计数正确、含不存在 id 时回填缺失、空数组 400、超上限 400 | 阶段0 |

### 5.5 短信 / 拨号（#15–16）

| 用例 | 前置 | 断言 | 分级 |
|---|---|---|---|
| `sms_validation` | — | slot 非 1/2 400；phone 不合正则 422；content 空/超长 422；设备不存在 404 `设备不存在` | 阶段0 |
| `sms_ratelimit_per_device` | 短 period env 连发 | 超限 429 文案无假剩余数（F-15）；不同设备互不影响 | 假设备 |
| `sms_success` | 假设备 Digest 通过 + `success:true` | 200 `{ok:true}`；假设备收到 `a=sendsms&sid&phone&content` 参数逐字正确（含中文/特殊字符编码） | 假设备（编码真机复核） |
| `sms_device_failure_502`（F-01） | 假设备分别回 success:false / 非 JSON / HTTP 500 / 超时 / Digest 失败 | 均 502+detail 对应文案，不再 200 ok:false；Digest 失败文案 `设备认证失败` | 假设备 |
| `dial_validation_and_ratelimit` | — | slot/phone 校验同短信；超限 429 | 阶段0/假设备 |
| `dial_success_params` | 假设备 token 接口 + `/ctrl` 回 code:0 | 200 `{ok:true,resp}`；p1–p7 参数与钳制（duration≥10 等）正确 | 假设备 |
| `dial_failure_502_and_token_refresh`（F-01/F-12） | 假设备 code≠0 / 缓存 token 失效后新 token 可用 / 取 token 失败 | 失败 502；token 失效自动刷新重试一次成功；取 token 失败 502 中文不 500 | 假设备 |
| `sms_dial_real_device` | 真机 + 真 SIM | 短信真达、拨号真通、TTS 播报；Digest qop/algorithm 与固件兼容 | 真机 |

### 5.6 批量 WiFi / SIM / 转发（#17–22）

| 用例 | 前置 | 断言 | 分级 |
|---|---|---|---|
| `batch_common_guards`（F-11） | 空数组 / 超 BMBATCHMAX / 含不存在 id / 重复 id | 空与超限 400 对应文案；results 与去重保序请求一一对应、缺失回填 | 阶段0 |
| `wifi_preview_current_and_unknown` | 假设备一台有 SSID 一台不可达 | current_wifi 正确/不可达 `(未知)`，preview:true，不下发配置 | 假设备 |
| `wifi_apply_ok_and_business_fail`（F-02） | 假设备 200+业务成功 / 200+业务失败 / 认证失败 | ok 逐台正确，业务失败不报 ok；假设备收到 apadd 参数 | 假设备（业务码真机） |
| `sim_batch_and_single`（F-01/F-02） | 假设备成功/业务失败/HTTP 500 | 批量 results 逐台 ok 且仅成功回写 DB；单台失败 502、成功 200 并回写；不存在 404 | 假设备 |
| `forward_method_mapping` | 假设备捕获 form | method 0/1/2/8/10/11/13/16/21/22/30/35/90/99/未知 各自 form 字段集与 §1 #21 映射逐字一致；batch/forward 等价 99 | 假设备 |
| `forward_real_device` | 真机 | 各 method 转发真生效（至少 99 与常用一两种） | 真机 |

### 5.7 批量配置（#23–27）

| 用例 | 前置 | 断言 | 分级 |
|---|---|---|---|
| `config_batch_guards` | 空/超 BMOTABATCHMAX；pattern 空/超长；replacement 超长 | 400 文案逐字对应 | 阶段0 |
| `config_read_ok_fail` | 假设备回 PROPF / 不可达 | configs 逐台 ok+全文 / ok:false `读取配置失败` | 假设备 |
| `config_preview_regex_flags` | 假设备固定配置 | i/m/s 生效；非法 flags/正则单台 ok:false；changed 判定正确；环视/反向引用按定版垫片行为（支持或明确报错，不静默改义） | 假设备 |
| `config_write_guards` | 替换后 JSON 无效/分隔符丢失/缺 wps,uip/结果空 | 单台阻止写入且 error 文案对应，假设备未收到写请求 | 假设备 |
| `config_write_readback_rollback`（F-19） | 假设备写后回读被篡改；回滚也失败 | 尝试回滚原配置；回滚失败 error 明确区分需人工处理；无变更台 changed:false 不写 | 假设备 |
| `config_preset_preview_write` | 假设备主配置合法/非法；未知 preset | 预览 replaced 含 10 段模板逐字一致；非法主配置/未知 preset 单台 error；写入后回读校验 | 假设备（模板真机生效） |

### 5.8 OTA（#28–29）

| 用例 | 前置 | 断言 | 分级 |
|---|---|---|---|
| `ota_guards_ratelimit` | 空/超限/连发 | 400/429 文案对应；限流维度与定版一致 | 阶段0 |
| `ota_check_has_update_logic` | 假设备 curVer/newVer/hasUpdate 组合 | hasUpdate 判定、currentVer/newVer、firmware_version 回写正确；失败 error 泛化不透传异常（F-25） | 假设备 |
| `ota_upgrade_latest_and_dispatch`（F-02） | 假设备无新版/有新版/升级后重启超时 | 无新版单台 error `已是最新版本`；有新版发 updOtaOnline；超时标未确认而非失败 | 假设备（真机升级全程） |

### 5.9 扫描（#30–31）

| 用例 | 前置 | 断言 | 分级 |
|---|---|---|---|
| `scan_start_validation`（F-16） | cidr 非法/IPv6/公网段/与本机不相交 | 400 `无效的网段: ...` 或定版文案；合法私有段 200+scanId 12 位 hex | 阶段0 |
| `scan_status_not_found_and_shape` | 随机 id / 刚启动 | 404 `扫描任务不存在`；进行中字段齐全 status 合法 | 阶段0 |
| `scan_discovers_fake_device`（F-04） | 假设备在测试网段、非默认凭据 | 扫描发现并入库，保存的凭据为实际成功凭据（非 admin 写死）；status 经 saving 到 done；found/scanned/total_ips 语义正确（F-16）；重复扫描不重复入库、IP 变更 upsert 正确 | 假设备 |
| `scan_single_flight`（F-16） | 扫描进行中再启动 | 第二个 409（定版文案） | 假设备 |
| `scan_real_lan` | 真机在局域网 | ARP/ping 预热、Digest 识别、入库信息（devId/SIM/信号/固件）与真机一致 | 真机 |

### 5.10 Metrics（#32）

| 用例 | 前置 | 断言 | 分级 |
|---|---|---|---|
| `metrics_disabled_not_registered` | 未设 BMMETRICS_TOKEN | 未登录 401、登录后 404 | 阶段0 |
| `metrics_token_required` | 设 token | 无/错 Bearer 401 对应文案；正确 200 文本含 bm_devices_total/online、bm_login_failures_total；登录失败后计数+1 且 reason label 正确 | 阶段0 |

### 5.11 前端契约（与 §6 对应，浏览器级）

| 用例 | 前置 | 断言 | 分级 |
|---|---|---|---|
| `fe_refresh_keeps_session_and_page`（F-05） | 登录后在各页刷新/深链直达 | 不踢登录、页面正确 | 阶段0 |
| `fe_notice_visible`（F-06） | 触发成功与失败操作 | 提示可见且自动消失 | 阶段0 |
| `fe_shortcuts_not_swallow_input`（F-21） | 短信/拨号/TTS 输入框打字含空格/r/Delete、IME 组字 | 输入正常不触发快捷键；框外快捷键仍工作 | 阶段0 |
| `fe_sms_dial_sim_failure_keeps_input`（F-01） | 假设备失败 | 显示失败、输入不清空 | 假设备 |
| `fe_401_no_loop_redirect_login`（F-14） | token 过期后操作 | 只发一次 logout、跳登录页、无递归刷请求 | 阶段0 |
| `fe_ota_wifi_confirm_set`（F-22） | 部分可升级/改表单 | 只执行确认集；预览失效；失败保留明细 | 假设备 |

---

## 6. 前端调用对照

前端全部 API 调用经 `frontend/src/api/endpoints.js`（25 个函数）+ `api/auth.js` 的 `/api/me`，无散落直调（grep 核对）。与后端 32 条对照：

### 6.1 已调用且对齐（路径/方法/字段逐条对得上）

`POST /api/login`（字段见 6.2-①）、`POST /api/logout`、`GET /api/health`、`GET /api/me`、`GET /api/devices`（page/page_size/q/group，读 online_count/offline_count）、`GET /api/numbers`、`GET /api/devices/groups`（失败静默回退空数组）、`POST /api/scan/start`（前端恒传 `{}`，即自动网段+默认凭据）、`GET /api/scan/status/{id}`（2s×60 轮询）、`POST /api/sms/send-direct`（deviceId/phone/content/slot）、`POST /api/tel/dial`（deviceId/phone/slot/tts，不传 duration 等用后端默认）、`POST /api/devices/{id}/alias|group|sim`、`DELETE /api/devices/{id}`、`POST /api/devices/batch/delete|wifi/preview|wifi|ota/check|ota/upgrade|config/read|config/preview|config/preset/preview|config/write|config/preset/write`、`GET /api/devices/{id}/detail`。CSRF 头由拦截器统一注入（`client.js:35-44`），`withCredentials:true`。

### 6.2 不一致 / 缺口清单

| # | 不一致 | 证据 | 处置 |
|---|---|---|---|
| ① | 登录写死 `username:'admin'`，后端 `BMUIUSER` 可改 | `endpoints.js:4` vs `config.py:25` | F-09 |
| ② | 短信/拨号/单台 SIM 不判 `ok:false` 假成功 | `useMessaging.js:43-84`、`useDetail.js:41-46` | F-01（后端改 502 + 前端查 ok） |
| ③ | 后端批量 SIM、批量转发、增强转发无前端入口（纯 API/死代码） | §1 #19/#21/#22 全仓无调用 | Rust 版保留 API 契约（原版一致），前端是否补入口待拍板，不默认发明 UI |
| ④ | CSRF cookie 名前端写死，后端 env 可改 | `client.js:15` vs `config.py:42` | 固定默认名并文档标注改名须同步前端，或前端从非敏感配置接口获取（新接口待拍板）；阶段 0 按写死名对等 |
| ⑤ | 扫描前端恒传 `{}`，cidr/group/user/password 能力无 UI | `stores/scan.js:25` | 保留后端能力；UI 是否补待拍板 |
| ⑥ | numbers 搜索占位符称可搜 IP，后端不搜 ip | `NumbersView.vue:16` vs `devices.py:296-302` | F-20 |
| ⑦ | 详情 `forwardconfig/wifilist` 前端未消费、后端 stub | `devices.py:329` | F-18 |
| ⑧ | 前端分页固定 100/页、发送卡下拉取 numbers 前 1000 条静默截断 | `stores/devices.js:27,132` | 保持契约；超 1000 张 SIM 的截断提示属体验修正，随 F-22 类一并处理 |
| ⑨ | 错误展示只取 `detail` 字符串，422 的 detail 数组会被渲染成 JSON | `useNotice.js:10-11` | errText 归一化数组 detail（F-25 配套） |
| ⑩ | 版本文案不一致（设置页 v5.2.0 vs health 5.1） | `SettingsView.vue:64` vs `auth.py:168` | F-24 |
| ⑪ | 趋势图写死假数据（online/offline/total/sim 四条线） | `DashboardView.vue:201-206` | 无真实历史数据则删图（连带 echarts），不得继续展示假数据；是否做真实趋势属新功能待拍板 |
| ⑫ | 401 拦截递归、刷新被踢、提示不可见、快捷键吞输入 | §4 F-05/F-06/F-14/F-21 | 按 §4 修复，前端用例 §5.11 |

### 6.3 前端路由（非 API，供 SPA fallback 对照）

`/`→重定向 `/dashboard`；`/login`、`/dashboard`、`/numbers`、`/settings`（后三者 requiresAuth），history base `/static/`（`router/index.js:3-36`）。即浏览器地址为 `/static/login` 等，F-05 的 fallback 须覆盖这四条及根路径。

---

## 附：未验证 / 待定版汇总

1. 框架默认行为（422 形状、HEAD、405、/docs 存在性、metrics 方法）未运行时验证——阶段 0 契约测试首跑即定版。
2. 设备业务码字段（WiFi/SIM/转发/OTA 的 success/code 语义）、Digest qop/algorithm 细节、短信 query 编码——需假设备录制 + 真机确认（F-02）。
3. 用户正则兼容策略（环视/反向引用/替换语法转换）——需收集真实 pattern 样本后定版；占位符示例已证明环视在用。
4. 待主人拍板：改密 API 是否新增（F-08）、扫描取消 API（F-16）、IPv6 设备支持范围（F-17）、批量 SIM/转发前端入口（6.2-③）、登录用户名方案（F-09）、Delete 快捷键去留（F-21）。

---

## 7. 阶段 1 新路由登记（Top 5 + 列表/详情对等起步）

- 登记日期：2026-12-14。依据：用户决定（`docs/roadmap.md` §1，v1 按
  Top 5 新增、推送接收端放 v1.1）+ 协调者已定路由契约，B 路实现中。
- **状态：阶段 1 目标/实现中。** 本节按已定契约先行登记，字段细节
  （响应字段全集、审计事件名、配置默认值）以协调者集成验证后的实际
  代码为准并回填校准；本节不构成「已实现」声明。§1–§6 与附录的
  阶段 0 内容不因本节改动。
- 通用语义（本节全部路由适用）：
  - 鉴权同 §0.2：全部需 token；写方法（POST）cookie 鉴权时需
    `X-CSRF-Token`，Bearer 豁免。未登录先 401、登录后未知路径才 404。
  - **单台失败真实状态码** + `{"detail":"..."}`，绝不 200 假成功
    （F-01）；设备不可达/业务失败/无法确认一律非 2xx，具体码位
    （400/404/502 等）以集成定版为准并回填本节。
  - **批量 200 + `results[]` 逐台 `ok`**；请求 id 去重保序，缺失 id
    显式回填 `{"id":<id>,"ok":false,"error":"设备不存在"}`（F-11），
    results 长度恒等于去重后请求数。批量上限与并发见各行。
  - 确认要求：标「需 confirm」的路由，请求体必须带 `confirm:true`，
    缺失/为 false 时拒绝执行并返回真实状态码 + `detail`（不下发设备
    命令）；前端确认弹窗语义见 `docs/frontend-deploy.md` 阶段 1 追加节。
  - 审计：写操作与敏感只读（http-log、card）记审计；审计不记密码、
    token、ICCID/IMSI 全文与日志原文中的密钥片段。事件名待集成校准。
  - 设备侧出站先过 SSRF 白名单（§2.5）；`BMDEVALLOWLOOPBACK` 仅开发
    mock 时放行回环，生产不开。`/ctrl` 超时由 `BMCTRLTIMEOUTMS` 控制
    （默认值待集成校准）。
  - 全部设备应答形态为 mock 假设，**未真机验证**（roadmap §7）。

### 7.1 路由表

| # | 方法 路径 | 鉴权/CSRF | 请求 | 响应 / 错误 | 确认/审计 |
|---|---|---|---|---|---|
| S1-1 | `GET /api/devices` | token | 同 §1 #7（page/page_size/q/group） | 同 §1 #7 分页信封 + online/offline 计数。**差异**：`status`/计数按 lastSeen 300s 窗口派生 online/offline（见 S1-12），不再永不离线（F-03 阶段 1 落地方式，派生细节待集成校准） | 只读，无审计 |
| S1-2 | `GET /api/devices/{id}/detail` | token | 路径 id int | 同 §1 #10 形状，但 `wifilist` **真调 askwfstore** 填充（修 F-18 stub）；拉取失败时 `wifilist` 为空且带 `wifi_error` 说明失败原因，不冒充「无 WiFi」。`forwardconfig` 仍为占位（结构化转发属 v1.1），不得用假数据填充。设备不存在 404 `detail` | 只读；详情拉取成功/失败对 lastSeen/status 的影响待集成校准 |
| S1-3 | `POST /api/tel/hangup` | token + cookie 时 CSRF | body `{"deviceId":int}` | 成功 200 `{"ok":true}`（字段待校准）；设备不存在/不可达/业务失败真实状态码 + `detail`，不假成功。设备侧 `/ctrl cmd=telhangup` | 无 confirm（止损动作不加确认门）；记审计 |
| S1-4 | `GET /api/devices/{id}/wifi/store` | token | 路径 id int | 200 返回设备已存 WiFi 列表（字段待校准）；失败真实状态码 + `detail`。设备侧 askwfstore。**响应不得含 WiFi 密码明文**（若设备应答含密码字段，服务端须剔除/打码，待集成校准确认） | 只读 |
| S1-5 | `POST /api/devices/{id}/wifi/delete` | token + cookie 时 CSRF | body `{"ssid":str,"confirm":true}` | 成功 200 `{"ok":true}`；缺 confirm 拒绝；ssid 不存在/设备失败真实状态码 + `detail`。设备侧 delwf。删当前连接热点会导致设备失联，前端须强提示（frontend-deploy 追加节） | **需 confirm**；记审计（含 ssid，不记密码） |
| S1-6 | `POST /api/devices/{id}/restart` | token + cookie 时 CSRF | body `{"confirm":true,"expected_instance_id":"…"}` | 成功 200 `{"ok":true}`（语义为命令已确认下发，设备重启结果不回读确认，文案不得宣称「重启成功」）；实例快照不匹配返回 409；缺 confirm 拒绝；失败真实状态码。设备侧 restart | **需 confirm**；记审计 |
| S1-7 | `POST /api/devices/batch/restart` | token + cookie 时 CSRF | body `{"device_ids":[12],"confirm":true,"expected_instances":{"12":"…"}}`；expected_instances 按设备 ID 精确覆盖所选集合；空数组 400；**上限 64 台**，超限 400 `detail` | 200 `{"results":[{"id","ip","ok",("error")}]}` 逐台结果；**并发 4、错峰下发**（防全 fleet 同时重启雪崩）；缺失 id 显式失败项（F-11）。缺 confirm 整批拒绝、不下发任何一台 | **需 confirm（强确认）**；记审计（含 id 列表） |
| S1-8 | `POST /api/devices/{id}/slot/{slot}/restart` | token + cookie 时 CSRF | 路径 slot ∈{1,2}（非法值真实状态码拒绝）；body `{"confirm":true,"expected_instance_id":"…","slot":2}` | body slot 必须与路径一致；其余同 S1-6。设备侧 slotrst | **需 confirm**；记审计（含 slot） |
| S1-9 | `POST /api/devices/batch/slot-restart` | token + cookie 时 CSRF | body `{"device_ids":[12],"slot":2,"confirm":true,"expected_instances":{"12":"…"}}`；slot 必填，expected_instances 按设备 ID 精确覆盖所选集合；上限/并发/错峰同 S1-7（待集成校准确认是否完全一致） | 200 + results 逐台 ok，缺失 id 显式失败 | **需 confirm（强确认）**；记审计（含 slot 与 id 列表） |
| S1-10 | `GET /api/devices/{id}/stat` | token | 路径 id int | 200 返回设备状态字段集（信号/卡槽状态等，字段全集待校准）；失败真实状态码 + `detail`。**禁批量轮询**：无批量 stat 路由，前端不得对列表逐台轮询 stat（限频口径待集成校准） | 只读 |
| S1-11 | `GET /api/devices/{id}/card?slot=` | token | 路径 id int；query `slot` ∈{1,2}（缺省/非法处置待校准） | 200 返回卡信息，**ICCID/IMSI 脱敏展示**（只露首尾少量字符，脱敏规则待校准；全文不出 API、不进审计/日志）；空卡形态待真机样本。设备侧 readcard | 只读敏感，记审计 |
| S1-12 | `POST /api/devices/{id}/ping` | token + cookie 时 CSRF | 路径 id int；无 body 或空 body（待校准） | 成功 200 并 **touch lastSeen**；`online/offline` 由 lastSeen 的 **300s 窗口派生**（窗口内 online、超窗 offline），列表/详情共用此派生（S1-1）。设备不可达真实状态码 + `detail`，且不 touch lastSeen | 无 confirm；审计与否待校准（高频探活建议不记或采样） |
| S1-13 | `GET /api/devices/{id}/http-log/switch` | token | 路径 id int | 200 返回设备 HTTP 日志开关状态（只读查询，字段待校准）；失败真实状态码。设备侧 askreqlog 类命令（确切 cmd 待校准） | 只读，记审计 |
| S1-14 | `GET /api/devices/{id}/http-log/count` | token | 路径 id int | 200 返回日志条数；失败真实状态码。设备侧 askhttplogcnt | 只读，记审计 |
| S1-15 | `GET /api/devices/{id}/http-log/{index}` | token | 路径 id int、index int（越界真实状态码 + `detail`） | 200 返回单条日志，**脱敏后展示**（URL/密钥片段打码，规则待校准）；失败真实状态码。设备侧 askhttplog。**清空日志（clearhttplog）不做**（roadmap §4），无对应路由 | 只读敏感，记审计（不记日志原文） |

### 7.2 与原版的差异（显式登记）

1. **新增路由**：S1-3~S1-15 原版均无（原版 83 个 ctrl 命令只用了
   teldial，见差距分析）；S1-1/S1-2 为原版 #7/#10 对等路由的阶段 1
   落地，差异在 wifilist 真调 + `wifi_error`、online 派生两处。
2. **缺失 id 显式失败**：批量 results 不再静默消失（F-11），与原版
   批量语义不同，依赖旧计数方式的脚本需改。
3. **真实状态码**：单台失败非 2xx + `detail`，不复刻原版 200+`ok:false`
   假成功（F-01）；批量仍 200+results。
4. **确认门**：重启/卡槽重启/WiFi 删除需 `confirm:true`，原版无此
   概念（原版亦无这些功能）；缺 confirm 不下发。
5. **脱敏**：card 的 ICCID/IMSI、http-log 条目、wifi/store 密码字段
   一律脱敏/剔除后出 API；原版详情 stub 无此面。
6. **新配置**：`BMDEVALLOWLOOPBACK`（仅开发 mock 放行回环）、
   `BMCTRLTIMEOUTMS`（ctrl 超时）为新增变量，原版无；默认值与
   解析校验待集成校准后登记到 §3 或 README 配置表。
7. **正则垫片原型不接路由**：阶段 1 垫片（regex 优先、fancy-regex
   兜底环视/反引、替换语法转换、1s 超时隔离）不改变 §1 #23–#27
   批量配置契约；正式接线时另行登记兼容语义与公告。
8. **推送接收端不在本节**：无接收/收件箱/事件中心路由，v1.1
   （roadmap §3）；本阶段不预留路径。

### 7.3 待集成校准清单（协调者回填）

- 各路由响应字段全集与成功文案、单台失败的具体状态码映射
  （不存在/白名单/认证失败/超时/业务失败/无法确认）。
- 审计事件名与字段、ping 是否记审计、stat 限频口径。
- 脱敏规则（ICCID/IMSI 露出位数、http-log 打码范围、wifi/store
  是否含密码字段及处置）。
- `BMCTRLTIMEOUTMS` 默认值、`BMDEVALLOWLOOPBACK` 真值判定与
  启动警告、mock binary 的 env 全集。
- 批量 slot-restart 上限/并发/错峰是否与 batch/restart 完全一致；
  错峰间隔取值。
- 真机样本回来后：各 cmd 的 code/val 形态与本节假设的差异
  （roadmap §7），差异逐项回填并标注验证日期。

## 8. 阶段 2 实现状态登记（2026-12-14）

后端核心功能对等完成（mock 验证，未真机）。原版 32 路由状态：
#1 部分（fallback 占位页偏离）、#2 部分（/static 深链 404）、
#3-#6 已实现、#7-#31 已实现（阶段1/2）、#32 metrics 已实现。
新增路由：POST /api/scan/cancel/{scan_id}、GET /api/audit、
POST /api/change-password（阶段0）。阶段1 S1-1~S1-15 已实现。

阶段2刻意偏离汇总（详见阶段2报告）：单台失败真实状态码不假成功；
批量上限统一64；WiFi/配置写入必须 preview_id 快照绑定（确认集=执行集）；
配置读默认打码、reveal 强确认审计；OTA upgrade 强 confirm、超时 unknown；
短信 client_request_id 幂等+5s 防重复；扫描私网/主机数/并发/限流边界、
超大网段拒绝、scanned=真实 probed；metrics 未设 token 404；
health 去 db_error；校验错误统一 400。

未实现：CORS、BMTRUSTEDPROXYHOPS、会话滑动续期、多数 BM* 调参 env
（硬编码默认值）、BMAUDITLOG* 文件形态、前端迁移（阶段3）、
推送接收端（v1.1）、快照手动恢复 API、设备凭据/配置加密落库。

## 9. v5.2.0（v1.2）推送/收件箱/事件中心登记（2026-12-14）

- `POST /api/push/device`：设备推送接收（免登录会话，须
  `X-Push-Secret` 或 `Authorization: Bearer`，与 `BMPUSHSECRET`
  常量时间比较；未配置 404、密钥错 401、公网来源 403、超 64KiB 413、
  限流 429）。`POST /api/push/{secret}` 为设备无法自定义头时的路径
  形态（密钥可能进日志，弱于请求头）。JSON 为主、form/query 兜底；
  解析失败存 raw + `parse_status=unparsed` 仍 200 防重试风暴，空体 400。
  幂等去重（501 smsMD5、tid、raw 哈希），重复回 `duplicate=true`。
  501 入收件箱，502/503 关联发送记录，601-623/641/642/401/402
  通话聚合/事件中心，998/100 只更新心跳不写事件。未知设备落库
  `device_id=NULL` 不丢弃。按键内容脱敏不存明文。
- `GET /api/push/status`（登录）：启用状态/端点模板/心跳窗口/保留期/
  计数/最近接收，绝不返回 secret 明文。
- `GET /api/inbox`、`POST /api/inbox/{id}/read`、
  `POST /api/inbox/read-all`、`GET /api/sms/sent`（登录）：收件箱
  搜索分页已读、发送状态机
  pending/accepted/sent/delivered/failed/unknown，旧筛选 dispatched 兼容映射至 pending，未关联事件可见。
  无批量导出。保留期 `BMPUSHRETENTIONDAYS` 默认 90 天，只删超期已读，
  未读永不自动删，0=不清理。
- `GET /api/events`、`GET /api/calls`（登录）：事件筛选分页、通话
  聚合与时长；raw 默认不返回，`raw=1` 登录态返回脱敏 raw。
- `POST /api/devices/batch/enhanced-forward/preview`：增强转发预览
  绑定设备实例身份+payload 哈希，执行带 preview_id 时校验
  确认集=执行集、原子消费；不带保持旧 API 兼容。
- 在线派生窗口 `BMHEARTBEATWINDOWSECS` 在本节原始版本为 300 秒，v5.4.2 起默认 2700 秒。设备 API 增
  `lastSeenSource`（heartbeat/probe/scan）/`lastHeartbeatTs`。
- 与第三方转发二选一：setinf 多 URL 轮询分流不能并行、clean 模板
  与标准字段解析互斥；开关下发未真机验证，向导不自动改设备配置。


## v5.2.1 契约变更（审查 P0/P1 修复）

- 批量配置预览绑定 instance_id+dev_id+mac，执行前整批核对，变化 409 零写入。
- 扫描无身份佐证轮换 instance 并标 identityUnconfirmed（设备 API 暴露）。
- 确认门：普通转发/SIM 批量/批量删除必须 `confirm:true`；增强转发必须 `preview_id`。
- 批量删除顶层 `ok` 全部成功才 true。
- restart/slotrst status 四态 accepted/completed/failed/unknown，受理≠完成。
- 短信 pending 租约超时转 unknown 可恢复；finalize_failed 字段。
- 推送 GET 形态可用（FORM query / `?p={JSON}`），鉴权同 POST；501 幂等键细化；
  敏感字段落库脱敏；502/503 按 smsSendMr 精确关联。
- schema v4：devices AUTOINCREMENT + identity_unconfirmed 列，旧库自动迁移。


### 扫描状态与取消

- `GET /api/scan/status/{scan_id}` 的活动状态为 `running`（探测）和 `saving`（写入已验证的设备）；`done`、`cancelled`、`error` 才是终态。探测与保存期间均不接受新扫描。
- `POST /api/scan/cancel/{scan_id}` 只在 `running` 阶段接受取消。HTTP 200 且 `cancel_requested:true` 表示请求已受理，最终结果仍应轮询；此前已验证的设备会继续保存。若保存先开始，HTTP 200 返回 `status:"saving"`、`cancel_requested:false`，不撤销保存；若已经结束则返回观测到的终态和 `already_finished:true`。未知任务返回 404。

### 在线探活设置
- 登录后 `GET /api/probe-policy` 返回部署间隔、网页保存的设置、生效间隔、在线窗口、最小间隔、设备数及并发上限，间隔及窗口使用秒。
- 登录后 `POST /api/probe-policy` 接收 `{"mode":"deployment"}`（跟随部署）或 `{"mode":"custom","interval_seconds":1200}`（网页覆盖；0 为关闭）。自定义间隔须为至少 5 分钟的整数分钟且小于在线窗口，否则返回 400。设置持久化到数据库，已开始的探活轮次不会被中断。

- 设备别名及分组写入须传读取时的 `expected_instance_id`，缺失返回 400，设备身份变化返回 409；`all` 为全部分组保留名，不接受作为新的分组名称。历史同名分组可重新命名。
- 登录后 `GET /api/scan/active` 返回 `{ok:true,job:null或当前任务}`；前端刷新后恢复活动任务，并在轮询异常时保留标识及取消入口。DHCP 地址被其他设备占用的历史记录（`__stale_`）即使仍有最近心跳也显示离线、号码不可用。
