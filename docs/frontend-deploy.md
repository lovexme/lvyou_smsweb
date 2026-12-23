# 前端对等与部署（阶段 0 / D 路）

> 现行单管理员密码模式：F4 的用户名输入方案已由仅密码登录取代，服务端自动使用原内部身份。旧 API 与原密码兼容；以下阶段 0 设计属历史记录。

- 依据：原版仓库本地 `~/workspace/projects/lvyou_smsweb`（HEAD `8fb613d`，只读复核）+ 报告 `~/workspace/goals/lvyou-smsweb-optimization/files/lvyou_smsweb-multi-agent-review-rust-2026-12-14.md`。
- 原则：**原版一致优先**。本文件不引用、不猜测任何 AI 文档内容，不发明新功能；新增功能只写准入方法（§5），清单留空待用户确认。
- 验证程度：静态读码复核（下文行号为本轮实读）；构建体积引报告实测（`/tmp` 副本 npm 构建，近似值）；未连真实设备、未实跑 install/systemd/Docker。Rust 版体积为估算，已标注。

## 结论先行

1. **前端：保留 Vue 源码整体迁移，不重写。** 原版前端约 4,623 行（报告口径），API 契约清晰；换框架/用 Rust 前端（Leptos/Yew 等）收益为零、风险全担。迁移 = 拷贝 `frontend/` + 只修 §2.3 的对等修复清单（全是原版已确认 bug，不是新功能）+ 删死代码/假数据（§2.2，每项标注与原版的差异）。
2. **部署：单进程单二进制**，消灭双 uvicorn 进程；systemd 非 root + 沙箱 + `EnvironmentFile`（0600）放密码，密码永不进 unit/argv；Docker 三阶段（node → rust → slim runtime），保留 host 网络（扫描局域网的硬需求，与原版一致）。
3. **URL 形态保持原版**：`base: '/static/'`、history base `/static/`（即页面 URL 为 `/static/dashboard` 等）。改成 `/dashboard` 是破坏书签的变更，对等阶段不做，留作用户拍板项（§2.5）。

---

## 1. 前端现状清单（复核证据）

### 1.1 技术栈与结构

| 项 | 现状 | 证据 |
|---|---|---|
| 框架 | Vue 3.4 + Vite 5.4 + Pinia 3 + vue-router 4.6 + axios 1.7 | `frontend/package.json`（version 5.1.0，与后端/health 的 5.1、README/Docker 的 5.2 漂移，报告 §4） |
| 图表 | echarts 6.1，仅 `StatsGrid.vue:44-49,83,96` 用（core 按需引入 LineChart） | grep 全仓仅此一文件 |
| UI 库 | **naive-ui 2.44 已声明、零 import**（约 19 个传递依赖白装） | `package.json:12`；grep `naive` 在 `src/` 零命中（本轮复核） |
| 字体 | Google Fonts Inter 外链（preconnect + css2） | `frontend/index.html:7-9`；内网离线是净负担（报告 §1.2） |
| 构建配置 | `base: '/static/'`，`outDir: dist`，无 manualChunks、无代理、无 sourcemap 配置 | `frontend/vite.config.js` 全文 10 行 |
| 锁文件 | pnpm-lock（lockfileVersion 9.0，integrity 哈希，Docker 用 `--frozen-lockfile`）是亮点；但 `.gitignore` 居然忽略 `frontend/pnpm-lock.yaml`（已入库文件不受影响，新克隆易误判） | `Dockerfile` 注释、`.gitignore` 第 3 行 |
| 入口 | `main.js`：createApp + Pinia + router，`setAuthStore(useAuthStore())` 后 mount；`App.vue` 只渲染 `<router-view>` + 主题加载 | `src/main.js`、`src/App.vue:14-22` |
| 样式 | 单文件 `styles/app.css` 840 行 + 各组件 scoped style；主题 `composables/useTheme.js`（localStorage 持久化，无首帧脚本，浅色刷新闪深色） | 报告 §1.2 |

目录：`views/` 4 页、`components/` 18 个、`composables/` 11 个、`stores/` 6 个（auth/devices/dialog/notice/scan/index）、`api/` 3 个（client/endpoints/auth）、`router/index.js`、`utils/format.js`、`styles/app.css`。

### 1.2 页面 / 路由

`src/router/index.js`：`createWebHistory('/static/')`，路由懒加载（动态 import）已做：

| 路由 | 页面 | 说明 |
|---|---|---|
| `/` | redirect → `/dashboard` | 注意 history base 是 `/static/`，实际 URL `/static/` → `/static/dashboard` |
| `/login` | `views/LoginView.vue`（155 行） | 只有密码框，无用户名（写死 admin，见 §1.5） |
| `/dashboard` | `views/DashboardView.vue`（242 行） | 统计卡 + 设备网格 + 短信/拨号面板 + WiFi/OTA/配置/详情/确认/输入 6 个弹窗，全部在此页挂载 |
| `/numbers` | `views/NumbersView.vue`（83 行） | onMounted 只 restore 不 refresh，直达为空；双分页器（报告 §1.2） |
| `/settings` | `views/SettingsView.vue`（182 行） | 只有主题/快捷键说明/关于，无改密入口（后端也无此 API） |

守卫 `router/index.js:44-53`：同步读 `authed`（初值 false），`restore()` 要等各 View onMounted 才跑 → **刷新必被踢回登录页（P0-5）**；兜底读 `localStorage.auth` 无人写，是死读。

### 1.3 构建产物结构与体积问题

报告实测（npm 构建近似，vite 5.4.21，729 modules，7.03s）：

- **Dashboard chunk 509 kB（gzip 174 kB）**，触发 Vite >500 kB 警告，主因 echarts——而它只为假趋势图服务（§1.4）。路由懒加载已做，问题不在分包策略，在依赖本身。
- index chunk 181 kB（gzip 69 kB）。
- 产物结构（Vite 默认）：`dist/index.html` + `dist/assets/index-[hash].js/css` + 各路由 chunk（Dashboard/Numbers/Settings/Login）+ 共享 chunk。原版后端 `main.py:516` 把 `BMSTATIC` 目录 mount 到 `/static`，`main.py:519-524` 只有 `GET /` 返回 index，**无 SPA fallback**：刷新 `/static/dashboard` 直接 404（与守卫问题叠加成双层失效，P0-5），且 index 无缓存头。

### 1.4 假趋势图（确认）

`DashboardView.vue:201-206` 四条趋势线写死：`online: [65,72,68,75,80,78,82]`、`offline/total/sim` 同理，与真实设备数无关，永不更新。`StatsGrid.vue` 用 echarts 渲染这四条假线，且 resize 监听不移除、不 dispose（报告 §3 前端 18）。统计卡数字本身真实，假的只是 sparkline。

### 1.5 已确认的前端 bug（对等修复清单的来源，详见 §2.3）

| # | 问题 | 证据（本轮复核） |
|---|---|---|
| F1 | 401 拦截器递归死循环：拦截器遇 401 调 `logout()`，logout 先调 API 后置 `authed=false`，logout 本身 401 → 无限刷 `POST /api/logout` | `stores/auth.js:24-33`（拦截器）、`:70-90`（logout 顺序）；`authed` 守卫挡不住，因为置 false 在 await 之后 |
| F2 | 提示全不可见：`NoticeBar.vue`/`ToastContainer.vue` 全仓零引用，`App.vue` 只渲染 router-view，各处 `setNotice` 无人渲染（P0-6） | grep 复核：两组件名在 `src/` 除自身文件外零命中 |
| F3 | 快捷键吞输入：`useKeyboardShortcuts.js` 无可编辑元素判断、无 IME 判断；Dashboard 的 Space/r 只排除 INPUT 不排除 TEXTAREA（短信框打不出空格/r），Delete 无焦点检查直接弹批量删除确认（P0-7） | `composables/useKeyboardShortcuts.js:4-19`、`DashboardView.vue` shortcuts 定义 |
| F4 | 用户名写死 admin：`loginApi` 发 `{username:'admin'}`，后端 `BMUIUSER` 改了就登不上 | `api/endpoints.js:4` vs `backend/config.py:25` |
| F5 | 密码 trim：`login()` 里 `uiPass.value.trim()`，首尾带空格的密码永远登不上；WiFi 密码同样 trim 改义 | `stores/auth.js` login 首行；报告 §1.2 |
| F6 | 会话恢复时序：守卫同步读初值 + restore 迟到（§1.2）；restore 里 health 失败即 logout（断网=被踢）；401 后不跳登录页、不清数据 | `router/index.js:44-53`、`stores/auth.js:92-109` |
| F7 | 假成功：短信/拨号/SIM 后端失败返回 200+`ok:false`，前端不查 ok 报成功并清空输入（P0-8） | 报告 §2 P0-8（后端语义归后端路，前端查 ok 归本路） |
| F8 | 死代码组件：`SkeletonLoader.vue`（77 行）零引用；`components/LoginView.vue`（42 行）与 `views/LoginView.vue` 重复且零引用；`useToast.js` 仅被未挂载的 ToastContainer 引用 | grep import 复核：18 个组件中被引用的 14 个，未引用 = NoticeBar/ToastContainer/SkeletonLoader/components/LoginView |

其余 P1/P2（loading 单布尔、竞态、OTA/WiFi 确认集≠执行集、配置 mode 残留、错误 detail 渲染、表单校验缺失等）见报告 §3 前端 15-20、§4；对等阶段只修 F1-F8 + 报告 P0，前端 P1 按阶段排（§4），不借重写之名顺手大改。

### 1.6 API 客户端现状

- `api/client.js`：axios 实例 `baseURL:''`、`withCredentials:true`；请求拦截器对非 GET/HEAD/OPTIONS 从 `board_mgr_csrf` cookie 读值塞 `X-CSRF-Token` 头（双提交）；token 不进 JS（httpOnly cookie），`setToken/clearToken` 是 no-op 兼容垫片。**无 timeout、无响应拦截器**（401 拦截器在 auth store 里装，见 F1）。
- `api/endpoints.js`：25 个函数（§2.4 表）；`api/auth.js`：`checkAuth` 探 `GET /api/me` + 清 legacy storage。
- 前后端契约逐条对得上，例外三处（报告 §1.1 末）：登录写死 admin（F4）、200+`ok:false` 不判（F7）、后端批量 SIM/转发/增强转发无前端入口（对等阶段**不补 UI**，补了就是新增功能，走 §5 准入）。

---

## 2. 前端对等策略

### 2.1 保留迁移 vs 重写：保留

| 方案 | 成本 | 风险 | 结论 |
|---|---|---|---|
| **A. Vue 源码整体迁移**（拷贝 `frontend/`，只修 F1-F8 + 删死代码） | 天级 | 低：UI 行为与原版逐像素一致，契约测试只需盯 API | **采用**（与报告 §5.3「前端原样保留 Vue」一致） |
| B. Vue 重写（同框架重构组件/service 层） | 周级 | 中：重新发现旧行为，收益只是代码整洁 | 不做；整洁问题（死代码、重复 CSS）用删除解决，不用重写 |
| C. 换框架 / Rust 前端 | 周级+ | 高：4,623 行全部重验，无任何用户可见收益 | 不做 |

迁移动作：`frontend/` 整目录拷入 Rust 仓库（保持 `package.json`/`pnpm-lock.yaml`/`vite.config.js` 形态），此后前端与后端同仓同版本发布。版本单一源：`package.json` version 与后端 crate version、health 返回值三处对齐（修原版 5.1/5.2 漂移），发布时由 CI 校验一致，不一致即失败。

### 2.2 删除清单（与原版的显式差异，每项可回滚）

这些是「删假/删死」，不是新功能；若用户要求像素级原样，可逐项恢复：

1. **删假趋势图 + echarts**：`DashboardView` 的 `trendData` 写死数据与 `StatsGrid` 的 sparkline 一并删，统计卡保留真实数字。无历史数据来源，做真趋势图 = 新增功能（需后端时序存储），走 §5。预期 Dashboard chunk 从 509 kB 降到几十 kB（报告 §1.2 估算，迁移后实测验收，§4）。
2. **删 naive-ui 依赖**：零 import，删了零行为变化，`pnpm install` 少约 19 个传递依赖。
3. **删 Google Fonts 外链**：改系统字体栈（`-apple-system, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif`）。内网离线不再等字体超时；视觉差异仅字体字形。
4. **删死代码**：`SkeletonLoader.vue`、`components/LoginView.vue`；`NoticeBar/ToastContainer` 二选一挂载（§2.3 F2），另一套连同 `useToast` 或 notice store 的冗余部分删除，不留双轨。
5. **删 legacy 垫片**：`client.js` 的 `setToken/clearToken` no-op、`TOKEN_KEY` 等常量、`auth.js` 的 storage 清理——新部署无旧版本残留包袱时可删；若要兼容原版浏览器里残留的 legacy key，保留 `auth.js` 清理逻辑一个版本。倾向保留清理、删 no-op 导出（改调用点）。

### 2.3 对等修复清单（F1-F8 的修法，全部小改）

- **F1 401 递归**：拦截器排除 `/api/login`、`/api/logout`、`/api/me` 三个端点；401 处理入口先同步置 `authed=false` 并设防重入标志，再异步发 logout（或干脆不发——cookie 已失效，本地清状态 + 跳登录页即可，服务端 token 靠过期/吊销）；集中 `forceLogout()` 重置 auth/devices/scan 等 store（修报告前端 14 的陈旧数据与密码残留），并 `router.push('/login')`。验收：伪造 401 时网络面板只有 1 次（或 0 次）logout 请求。
- **F2 提示挂载**：`App.vue` 根部挂一套（推荐 NoticeBar 接现有 notice store，调用点最多；ToastContainer 的 `useToast` 几乎无调用点，删）。加自动消失（ok/info 3s、err 5s，可手动关）、`aria-live="polite"`。Confirm/Prompt 弹窗现只挂 Dashboard，Numbers/Settings 用到确认框时会缺失——一并上移到 App 根（报告前端 19 的 BaseModal 方向只做挂载上移，不重构弹窗本身）。
- **F3 快捷键**：`useKeyboardShortcuts` 统一过滤：事件目标为 input/textarea/select/contenteditable、弹窗打开中、`e.isComposing`（IME）、`e.repeat`、带 Ctrl/Meta/Alt 的组合（Ctrl+K 除外，它本就是组合键且只聚焦搜索框）一律放行不拦截。Delete 改为需组合键（如 Ctrl+Delete）或直接去掉——倾向去掉，批量删除有按钮；保留与否用户拍板，默认去掉并在 Settings 快捷键说明里同步（修原版说明与实际不符）。
- **F4 用户名**：登录页加用户名输入框，预填 `admin`，`loginApi(username, password)` 透传。保持单共享账号模型不变（多用户是新增功能，走 §5）；这样 `BMUIUSER` 改名后仍可登录，与后端配置对齐。备选（固定 admin 并删 `BMUIUSER`）会动后端契约，不选。
- **F5 trim**：密码不 trim（登录、WiFi 密码同理）；空判断用 `password === ''`。SSID/别名/分组名等非凭据字段可 trim（与原版一致即可，不扩大改动面）。
- **F6 会话恢复时序**：auth store 三态 `unknown | authed | guest` + 单飞 `restore()`（并发调用共享同一 Promise）；路由守卫改 async：`requiresAuth` 且状态 unknown 时 `await restore()` 再判定；已登录访问 `/login` 跳 `/dashboard`。restore 只认 `GET /api/me` 结果：401 → guest；网络错误/5xx → 保持 unknown 并提示重试，**不销毁会话**（删 health 失败即 logout 的逻辑，health 只做展示）。删 localStorage 死读。时序：`main.js` 在 mount 前启动 restore（不阻塞首屏渲染，守卫负责等）。
- **F7 假成功（前端半边）**：短信/拨号/SIM 保存检查响应 `ok` 字段，`ok:false` 按失败处理：报错（用后端 detail/message）、保留输入不清空。后端是否改 502 由后端路定，前端两种都兼容（查 ok + catch）。
- **F8 死代码**：见 §2.2 第 4 项。

### 2.4 API 客户端契约（前端实际调用面，对等基线）

下表为 `endpoints.js` + `auth.js` 全部调用，Rust 后端必须逐条对等（路径/方法/字段/状态码/错误体 `{detail}` 形态）；契约测试以此表为清单（阶段 0 交付物，§4）。

| 方法 | 路径 | 前端函数 | 备注 |
|---|---|---|---|
| POST | `/api/login` | loginApi | body `{username, password}`（F4 后 username 透传）；成功靠 Set-Cookie |
| POST | `/api/logout` | logoutApi | |
| GET | `/api/me` | checkAuth | 返回 `{username, expiresIn}`；401 = 未登录 |
| GET | `/api/health` | healthApi | 公开；版本字段与前端对齐 |
| GET | `/api/devices?page&page_size&q&group` | fetchDevicesPage | 分页信封 `{items,total,page,page_size,pages,online_count,offline_count}` |
| GET | `/api/numbers?page&page_size&q&group` | fetchNumbersPage | 同信封（无 online/offline 计数） |
| GET | `/api/devices/groups` | fetchDeviceGroups | `{items}`；前端容错返回 [] |
| POST | `/api/scan/start` | startScan | 返回 scan_id（字段名以契约测试锁定） |
| GET | `/api/scan/active` | getActiveScan | `{ok,job}`：恢复活动任务，空为 null |
| GET | `/api/scan/status/{id}` | getScanStatus | 正常 2s；连续失败后 10s 重试，保留取消入口 |
| POST | `/api/sms/send-direct` | sendSms | 查 `ok`（F7） |
| POST | `/api/tel/dial` | dialDevice | 查 `ok`（F7） |
| POST | `/api/devices/{id}/alias` | setDeviceAlias | `{alias,expected_instance_id}`；身份变化 409 |
| POST | `/api/devices/{id}/group` | setDeviceGroup | `{group,expected_instance_id}`；身份变化 409；all 为保留名 |
| DELETE | `/api/devices/{id}` | deleteDeviceById | |
| GET | `/api/devices/{id}/detail` | fetchDeviceDetail | |
| POST | `/api/devices/{id}/sim` | saveDeviceSim | 查 `ok`（F7） |
| POST | `/api/devices/batch/delete` | batchDeleteDevices | `{device_ids}` |
| POST | `/api/devices/batch/wifi/preview` | previewWifiBatch | |
| POST | `/api/devices/batch/wifi` | applyWifiBatch | |
| POST | `/api/devices/batch/config/read` | readDeviceConfigs | `{device_ids}` |
| POST | `/api/devices/batch/config/preview` | previewDeviceConfig | |
| POST | `/api/devices/batch/config/preset/preview` | previewConfigPreset | `{device_ids, preset}` |
| POST | `/api/devices/batch/config/write` | writeDeviceConfig | |
| POST | `/api/devices/batch/config/preset/write` | writeConfigPreset | `{device_ids, preset}` |
| POST | `/api/devices/batch/ota/check` | checkOtaBatch | `{device_ids}` |
| POST | `/api/devices/batch/ota/upgrade` | upgradeOtaBatch | `{device_ids}` |

客户端统一约定（迁移后）：axios `withCredentials:true` 不变；CSRF 双提交不变（cookie 名 `board_mgr_csrf`、头 `X-CSRF-Token`，与原版一致以便双跑/回滚时 cookie 通用）；新增 axios `timeout`（原版无，请求可无限挂——设 30s，扫描启动/批量类长请求按端点放宽，属修复非功能）；错误归一化 `errText` 处理 422 detail 数组（报告前端 20），不把 JSON 数组直接弹给用户。cookie 名、CSRF 派生、token TTL 与原版一致由后端路保证，前端只依赖上表。

### 2.5 SPA fallback 与静态缓存头（Rust 后端实现，前端配合）

路由优先级（单进程内）：

1. `/api/*`、`/metrics` → API 路由，未命中返回 JSON 404（**绝不 fallback 到 index**，否则前端把 HTML 当 JSON 解析出怪错）。
2. `/static/assets/*` 等带 hash 的构建产物 → 嵌入文件命中则返回，未命中 404（同样不 fallback，避免旧 index 引用已删 chunk 时拿到 HTML 冒充 JS）。
3. 其余 GET/HEAD 且 `Accept` 含 `text/html` → 返回 `index.html`（覆盖 `/`、`/static/`、`/static/dashboard`、`/static/numbers`、`/static/settings` 及任意深链，修 P0-5 后端半边）。非 HTML 的未知路径 404。

缓存头：

| 资源 | Cache-Control | 理由 |
|---|---|---|
| `index.html`（含 fallback 响应） | `no-cache`（可存但必须 revalidate，带 ETag） | 升级后立刻拿到新 chunk 引用，修原版无缓存头 |
| `assets/*-[hash].js/css` | `public, max-age=31536000, immutable` | 文件名含内容 hash，永不变化 |
| 其他静态（favicon 等无 hash） | `public, max-age=3600` + ETag | 折中 |

压缩：tower-http `CompressionLayer`（gzip/br 按 Accept-Encoding），或构建期预压缩后嵌入——倾向前者（简单，CPU 代价对内网单用户可忽略）；index/chunk 的 ETag 用内容 hash（rust-embed 元数据或自算），支持 `If-None-Match` 304。安全头（原版全无，报告 §1.3）：`X-Content-Type-Options: nosniff`、`Referrer-Policy: same-origin`、`X-Frame-Options: DENY`；CSP 需先盘点内联样式/脚本再上（Vue scoped style 是外链 css 文件，主题首帧脚本若加内联需 hash 放行），列入阶段 3 验收，不在对等初期冒进。

URL 形态拍板项：保持 `/static/*` 页面 URL（对等默认）vs 改根路径 `/dashboard`（更干净，但旧书签/文档链接失效，需 301 兼容层）。本路建议对等期保持原样，切换部署稳定后再议。

### 2.6 rust-embed 嵌入流程

- **嵌入对象**：`frontend/dist` 全目录，`#[derive(RustEmbed)] #[folder = "frontend/dist"]`（路径相对 crate 根，实际布局以仓库结构定）。`BMSTATIC` 环境变量保留为覆盖开关（与原版同名）：设了就从该目录读静态文件（热替换 UI/调试），未设用嵌入版——与报告 §5.3 一致，也是回滚时只换 UI 的逃生口。
- **构建顺序**（CI 与本地一致，写进构建脚本/Makefile 目标，不靠人记）：
  1. `cd frontend && pnpm install --frozen-lockfile && pnpm run build`（pnpm 版本以 `package.json` 的 `packageManager` 字段锁定，修原版三处版本不一致：install.sh 装 pnpm@9、Dockerfile 装 pnpm@10；迁移时统一并写死）。
  2. `cargo build --release`（rust-embed 在编译期读 dist 嵌入）。
  - `build.rs` 只做校验：`frontend/dist/index.html` 不存在或为空 → 编译报错并给出第 1 步命令；**不在 build.rs 里调 pnpm**（离线/交叉编译/CI 缓存都会被它拖死）。`cargo:rerun-if-changed=frontend/dist` 保证 dist 更新后重嵌。
- **开发模式**：前端 `pnpm dev`（Vite dev server）+ `vite.config.js` 加 `server.proxy: { '/api': 'http://127.0.0.1:8000' }`，后端 `cargo run`；或只跑后端用 `BMSTATIC=frontend/dist`。rust-embed 的 `debug-embed` feature 不开（debug 构建默认从文件系统读 folder，改前端 build 后刷新即生效，无需重编 Rust——需在落地时实测确认该行为与所用版本一致）。
- **体积估算（未实测）**：删 echarts 后 dist 原始约 250–400 kB（index 181 kB + Dashboard 几十 kB + 其余路由/css），gzip 后约 90–130 kB；嵌入对二进制体积增量 <0.5 MB。Rust 单二进制 stripped 估 8–18 MB（axum/tokio/reqwest/rusqlite bundled，musl 静态更靠上沿）。对比原版：双 uvicorn RSS 120–240 MB → 单进程 15–40 MB（报告 §5.6 估算），Docker 镜像原版自称 ~80 MB，Rust 版 slim runtime + 二进制估 30–50 MB。全部为估算，阶段 1 产出实测数字回填本文。

---

## 3. 部署对等与差异

### 3.1 原版部署问题复核（证据）

| 面 | 问题 | 证据 |
|---|---|---|
| install.sh（471 行） | **漏拷 4 个后端模块必崩**：只拷 main/config/db/security + routes，漏 audit/device_client/http_client/ratelimit（P0-1） | `install.sh:215-226` 本轮实读；Docker 整目录 COPY 掩盖 |
| | 目标机需 python+venv+node+pnpm 且联网拉包；`pip install --upgrade pip` + `requirements.txt` 全 `>=` 无锁无哈希 | `install.sh:204-210,243-248`；报告供应链段 |
| | 无法原地升级：旧服务占端口 `check_port` 直接退出（升级前必须手动停服且无提示闭环） | `install.sh:177,447` |
| | 密码处理全线危险：回车默认 admin（`:154-157`）；conf 未转义 heredoc 写入后被 root `source` 执行（`:112,189-196`，特殊字符可达 root 代码执行 P0-4）；sed 渲染 unit 含 `&`/`\|`/换行可注入；`--ui-pass` 进 argv/进程列表/历史（`:431`）；先写后 `chmod 600` 有窗口 | 报告 P0-2/3/4 |
| | 非原子无回滚：先删静态再构建，失败留半成品；健康检查只看 `systemctl is-active`（`:289-295`），不验 HTTP/登录 | 报告部署 21 |
| systemd 双进程 | v4 `0.0.0.0` + v6 `::` 两份 unit、两个 uvicorn、同 DB；`User=root`、零沙箱；**密码明文 `Environment=BMUIPASS={{UIPASS}}` 写进默认 0644 的 unit**，本机任意用户可读（P0-3）；`lvyou pass` 只改 conf 不改 unit，改密不生效还提示成功 | `systemd/board-manager-v{4,6}.service` 全文（本轮实读）、`scripts/lvyou:119-167`（报告） |
| | 双进程税：token/限流被迫落 SQLite 跨进程共享，扫描状态在进程内存（v4 发起 v6 查不到），审计双写轮转竞态 | 报告 §5.2 |
| Docker | 亮点：多阶段、frozen-lockfile、非 root uid1000、healthcheck 查 DB。问题：**无 `.dockerignore`**（本轮确认文件不存在，构建上下文含 .git/data 等）；基础镜像 `node:20-slim`/`python:3.11-slim` 无 digest 浮动；compose `BMUIPASS=${BMUIPASS:-admin}` 默认口令（P0-2）；host 网络（扫描必需）但无 `cap_drop`/`read_only`/`no-new-privileges`；entrypoint 双进程任一退出全停、IPv6 不可用时整服务陪葬 | `Dockerfile`、`docker-compose.yml:13`、`docker-entrypoint.sh`（本轮实读） |
| CI | 三条 workflow 重复构建推送（docker-publish/docker-push/manual-push），docker-publish 每日定时重建（cron `38 23 * * *`）+ 未锁依赖 = 自动发布未评审变更；无测试/lint/漏洞扫描/SBOM；actions 钉版不一致（一处 SHA 钉版、一处 `@v3` 浮动）；`platforms: all` 与 `linux/amd64,linux/arm64` 并存 | `.github/workflows/*.yml`（本轮 grep 复核） |
| 其他 | `.gitignore` 漏 `.env`/`*.db`/log 且误列 pnpm-lock；`start.sh` 手动双进程同 entrypoint 问题；uninstall 不删含明文密码的 `*.bak.*`；版本漂移 5.1/5.2；称 MIT 无 LICENSE | 报告 §4 |

### 3.2 Rust 版部署方案（单二进制）

形态：一个静态（musl 优先）二进制，内嵌前端；目标机零运行时依赖（仍需系统 `ip`/`ping` 两个命令做扫描预热/ARP，与原版相同，见下 systemd 沙箱注意事项）。多架构发布矩阵 x86_64/aarch64（armv7 视用户设备再定），CI 产出带 sha256 校验和的 release 包。

目录布局（与原版 `/opt/board-manager` 区分，避免双跑期互相覆盖；数据可指向原版 DB 直接接管）：

```
/opt/lvyou-smsweb/releases/<version>/lvyou-smsweb   # 版本化二进制，只读
/opt/lvyou-smsweb/current -> releases/<version>     # symlink，原子切换/回滚
/etc/lvyou-smsweb/env                               # 0600 root:root，全部 BM* 配置含密码
/var/lib/lvyou-smsweb/                              # 0700 lvyou:lvyou，data.db(+wal/shm)、audit.log、backups/
```

#### systemd（模板：`deploy/lvyou-smsweb.service`）

- 单 unit、专用系统用户 `lvyou`（`User=lvyou`，nologin shell），`StateDirectory=lvyou-smsweb`、`ConfigurationDirectory=lvyou-smsweb`。
- **密码只进 `/etc/lvyou-smsweb/env`（0600）**，unit 里只有 `EnvironmentFile=/etc/lvyou-smsweb/env` 一行引用；unit 本身 0644 可公开。密码永不出现在 unit、argv、进程列表。备选 `LoadCredential=`（密码文件经 `$CREDENTIALS_DIRECTORY` 读，不进 environ）更干净，但要求后端支持读凭据文件——与后端路确认后二选一，默认 EnvironmentFile 保 `BM*` 兼容。注意：EnvironmentFile 里的值在 `/proc/<pid>/environ` 对同用户与 root 可见，这是选 LoadCredential 的理由，写入风险项。
- 沙箱（模板已含，逐项需在目标机 `systemd-analyze security` + 扫描实测后定稿）：`NoNewPrivileges`、`ProtectSystem=strict` + `ReadWritePaths=/var/lib/lvyou-smsweb`、`ProtectHome`、`PrivateTmp`、`ProtectKernelTunables/Modules/ControlGroups`、`ProtectClock`、`ProtectHostname`、`LockPersonality`、`RestrictRealtime`、`RestrictSUIDSGID`、`RemoveIPC`、`CapabilityBoundingSet=`（空）、`RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK`（`ip` 命令需 netlink）、`SystemCallArchitectures=native`。
  - **扫描相关禁区**：不要开 `PrivateDevices`（可能影响 ping 的 ICMP socket 路径）、不要开 `PrivateNetwork`（显然）、`ProtectProc`/`ProcSubset` 动之前先验证 `/proc/net/arp` 读取（原版 ARP 预热依赖）；`SystemCallFilter=@system-service` 会否挡住 exec `ping`/`ip` 子进程需实测，不确定就先不加、只用上面保守集。ping 若需 raw socket：优先 `net.ipv4.ping_group_range` sysctl 放行 lvyou 组，或给系统 ping 二进制 setcap，**不给主进程 CAP_NET_RAW**。
- `Restart=on-failure`（原版 `always` 会掩盖配置错误无限重启；默认口令拒绝启动时应停在 failed 让用户看见）+ `RestartSec=2`；`After=network-online.target` + `Wants=network-online.target`（扫描要本机网段信息，原版 `network.target` 可能网卡未就绪）。
- 改密/改端口 = 改 env 文件 + `systemctl restart`，一条路径、必然生效（修 P0-3）；随附小脚本若做，只做「编辑 env（0600、隐藏输入）→ restart → health 检查」，不复刻原版 `lvyou` 的 conf/unit 双写。改密后旧 token 吊销由后端保证。

#### Docker（模板：`deploy/Dockerfile`、`deploy/.dockerignore`、`deploy/docker-compose.yml`）

- 三阶段：① node 构建前端（pnpm 版本锁定 + frozen-lockfile）→ ② rust 构建二进制（先拷 Cargo.toml/lock 做依赖缓存层，或 cargo-chef；`--locked`）→ ③ `debian:*-slim` runtime：只装 `iproute2 iputils-ping ca-certificates curl`（curl 供 healthcheck，或后端提供 healthcheck 子命令后去掉），非 root uid1000，数据卷 `/var/lib/lvyou-smsweb`。
- 基础镜像全部钉 digest（`node:20-slim@sha256:...` 等，落地时取当时 digest 并定期更新）；Rust 工具链版本以 `rust-toolchain.toml` 锁定。
- compose：`network_mode: host`（与原版一致，扫描必需；文档明示 host 网络下端口映射无效、容器与宿主同网段的暴露面）；`BMUIPASS: ${BMUIPASS:?必须设置}`（未设直接报错，修 P0-2 的 `:-admin`）；密码优先 `env_file`（0600）而非 compose 明文；`cap_drop: [ALL]`、`read_only: true` + `tmpfs: /tmp`、`security_opt: [no-new-privileges:true]`；healthcheck 查 `/api/health`。
- `.dockerignore` 模板已备：`.git`、`data/`、`*.db*`、`.env*`、`frontend/node_modules`、`frontend/dist`（镜像内重建）、`target/`、日志与备份。原版无此文件，`COPY backend/` 还会把 `__pycache__` 带进镜像。
- CI：合并为一条 workflow：tag 触发构建多架构镜像 + 二进制 release；PR 只构建+测试不推送；删每日定时重建（或改为只构建不推送的依赖漂移哨兵）；加 `cargo test`/`cargo clippy`、前端 build、镜像漏洞扫描；actions 全 SHA 钉版。

#### 升级 / 回滚

1. 升级前：备份 DB（§3.2 数据目录与 SQLite 备份）+ 记录当前版本（`current` symlink 指向）。
2. 新版本二进制落 `releases/<new>/`，校验 sha256，`ln -sfn` 原子切 `current`，`systemctl restart`。
3. 健康门：重启后轮询 `/api/health`（含 DB 检查）+ 登录冒烟，超时/失败自动切回旧 symlink 并重启、报错退出（不留半成品，修原版非原子问题）。
4. 回滚 = 切 symlink + restart，前提是 DB schema 向后兼容（对等期保持原 schema，报告 §5.3；任何 schema 变更必须附带降级说明，否则该版本标记不可直接回滚、只能恢复备份）。
5. 保留最近 3 个 release，旧的清理；env 文件升级时不覆盖（新变量给默认值并在 release notes 列明）。
6. Docker 版升级 = 拉新 tag 镜像重建容器，数据卷不变；回滚 = 换回旧 tag。`latest` 只作便利，不作生产引用（钉版本 tag）。

#### 数据目录与 SQLite 备份

- 数据目录 0700、DB 与审计日志 0600（原版全明文且不收紧，报告 §1.3；设备密码/token 明文落库是 Digest 协议与原 schema 所限，加密是独立课题不捆重写——但文件权限先收紧）。
- 备份方式：在线用 `sqlite3 data.db ".backup backups/data-YYYYMMDD-HHMMSS.db"` 或 `VACUUM INTO`（WAL 模式下不要直接 cp 主文件，会漏 wal 里的已提交事务）；停服冷备可整目录打包。升级脚本内置升级前自动备份一步。
- 保留：每日备份保留 7 份 + 升级前备份保留到下次成功升级；备份文件同 0600，异机拷贝走用户自己的通道（不在本方案内发明云备份功能）。
- 恢复演练列入阶段 3 验收：备份 → 删库 → 恢复 → 登录/设备列表核对，实测过才算数。
- 双跑/切换期：Rust 版可直接指向原版 `data.db`（同 schema、同 `BM*` env、同 cookie 名），切换 = 停 Python 双进程 → 起 Rust 单进程；回滚反之。**任一时刻只有一个写者**，不双写（报告 §5.7）。

#### 双栈监听（单进程）

- 一个进程两个监听 socket：`0.0.0.0:<port>` + `[::]:<port>`，v6 socket 设 `IPV6_V6ONLY=1` 避免与 v4 抢绑（tokio/axum 需用 socket2 建 listener 后 `TcpListener::from_std`，或两条 `axum::serve` 共享同一 Router/State 并 `tokio::join`）。
- 失败策略（与原版差异，显式标注）：原版 entrypoint 任一进程退出全停（v6 不可用整服务陪葬）。Rust 版建议 **v4 绑定失败 = 启动失败退出**（端口被占等真错误要暴露）；**v6 绑定失败 = 告警日志 + 降级单栈继续**（很多内网盒子关了 v6），是否可配置（如新增 env 开关）由后端路定，新增变量需在文档表登记。端口仍由 env 配置（与原版 `SERVER_PORT`/unit 端口语义对齐，具体变量名以后端配置表为准）。
- 「双栈」仅指 Web 访问面；IPv6 设备扫描/连接原版即未实现（报告 §1.1），对等期不补，文档明示，避免用户误解。

### 3.3 部署差异要点速览

| 面 | 原版 | Rust 版 |
|---|---|---|
| 进程 | 双 uvicorn（v4/v6 各一） | 单进程双监听 |
| 运行用户 | systemd root / Docker uid1000 | 两边都非 root 专用用户 |
| 密码存放 | unit 明文 0644 + conf 被 source + argv | env 文件 0600（或 LoadCredential），unit/argv 无密码 |
| 默认口令 | admin/admin 可启动 | 未设/默认拒绝启动（后端保证，部署模板 `?` 兜底） |
| 目标机依赖 | python+venv+node+pnpm+联网 | 二进制 + 系统 ip/ping；Docker 镜像自包含 |
| 前端交付 | 目标机现场 pnpm build / 镜像内 build 后拷 static | 编译期嵌入二进制，`BMSTATIC` 可覆盖 |
| 升级 | 占端口无法原地升级、非原子 | symlink 原子切换 + 健康门 + 自动回滚 |
| CI | 三流水线 + 每日重建自动发布 | 单流水线、tag 发布、带测试/扫描 |
| 镜像/内存 | ~80 MB 镜像、RSS 120–240 MB（估算） | 估 30–50 MB、RSS 15–40 MB（待实测） |

---

## 4. 阶段划分：前端/部署交付物与验收标准

阶段框架与报告 §5.7 一致（0 契约 → 1 只读影子 → 2 扫描/短信/拨号切流 → 3 补齐切单二进制）；本节只列前端/部署侧交付物，每项可验证（命令/操作 + 期望结果），不写「基本可用」式验收。

### 阶段 0：契约与基线（不写业务代码）

交付物：
- 本文件 + `deploy/` 模板（systemd unit、Dockerfile、.dockerignore、compose 草案）。
- 前端迁移清单确认：拷贝范围、§2.2 删除清单、§2.3 修复清单，经用户确认（尤其删假图、Delete 快捷键去留、URL 形态保持 `/static/`）。
- API 契约清单（§2.4 表）作为契约测试输入，交后端路/测试路。
- 原版前端构建基线记录：dist 文件清单与各 chunk 体积（gzip 前后），作为对等对比锚点。

验收：
- [ ] 原版前端在干净环境 `pnpm install --frozen-lockfile && pnpm run build` 成功，chunk 体积记录在案（Dashboard ~509 kB 量级复现或记录差异原因）。
- [ ] §2.4 表与原版后端路由逐条核对无遗漏（前端调用面 26 条含 `/api/me`）。

### 阶段 1：只读影子（前端可切换指向 Rust 后端）

交付物：
- `frontend/` 迁入 Rust 仓库；F1/F2/F3/F4/F5/F6/F8 修复 + §2.2 删除落地；Vite dev proxy。
- rust-embed 嵌入 + SPA fallback + 缓存头（§2.5/2.6）；`BMSTATIC` 覆盖可用。
- systemd unit 与 Docker 镜像可跑（只读影子部署形态），env 文件 0600、非 root。

验收：
- [ ] 构建顺序一条命令走通（前端 build → cargo build）；删 `frontend/dist` 后 cargo build 报清晰错误而非静默嵌空。
- [ ] 深链刷新：登录后直接刷新/新开 `/static/dashboard`、`/static/numbers`、`/static/settings` 均 200 且不被踢回登录页；未登录访问跳 `/login`；已登录访问 `/login` 跳 dashboard。
- [ ] 401 行为：会话失效后任意请求只触发一次登出流程（网络面板无 logout 刷屏），自动跳登录页，旧设备数据不残留。
- [ ] 提示可见：登录成功/失败、刷新、扫描进度等 notice 在页面上实际可见并自动消失。
- [ ] 快捷键：短信输入框可正常打空格/r/Delete 删字、IME 选词空格不被吞；框外 Ctrl+K 聚焦搜索仍可用。
- [ ] 登录：`BMUIUSER` 改为非 admin 后可用新用户名登录；密码首尾带空格可登录（与后端设置一致时）。
- [ ] 缓存头：`curl -I` 验证 index `no-cache`、assets `immutable`、未知 `/api/*` 返回 JSON 404、未知 assets 404 不返回 HTML。
- [ ] 体积：Dashboard chunk gzip 较基线显著下降（预期从 174 kB 降到几十 kB 量级，实测数字回填 §2.6）；二进制体积、RSS、启动时间实测回填。
- [ ] 部署：`systemd-analyze security lvyou-smsweb` 输出记录在案；unit 文件内 grep 不到密码；`ps aux` 无密码；Docker 镜像非 root 运行、compose 未设 `BMUIPASS` 时拒绝启动。

### 阶段 2：扫描/短信/拨号切流

交付物：
- F7 假成功前端半边落地（查 `ok`、失败保留输入）；扫描轮询/进度提示在新后端下行为对等（进度可见、无取消是原版现状，补取消走 §5 或后端 P1 批次，不在本阶段偷加）。
- 假设备/真机环境下的前端全流程走查记录（登录→扫描→列表→短信→拨号）。
- 升级/回滚脚本（symlink 切换 + 健康门 + 升级前备份）可执行版。

验收：
- [ ] 短信发送失败（假设备返回失败）时前端明确报错且输入保留；成功时才清空。
- [ ] 扫描全过程进度/结果提示可见；v4/v6 两个入口访问同一服务、扫描状态一致（单进程，无原版跨进程查不到问题）。
- [ ] 升级演练：旧版→新版切换后 health 通过；故意给坏二进制时自动回滚到旧版且服务恢复；全程数据不丢。
- [ ] 改密演练：改 env 密码 + restart 后旧密码失效、新密码可登录、旧会话被吊销（后端保证，前端表现为跳登录页）。

### 阶段 3：功能对等补齐与部署切单二进制

交付物：
- 全部弹窗（WiFi/OTA/配置/详情）在 Rust 后端下对等走查；报告前端 P1 中已排期项（如 loading 分域、竞态序号、OTA/WiFi 确认集）按用户选定范围落地，未选定的明确列为遗留。
- CSP 等安全头上线（盘点内联资源后）；CI 单流水线（tag 发布多架构镜像+二进制、PR 测试、漏洞扫描）。
- 备份/恢复文档与演练记录；卸载清理（删 unit/env/数据需显式确认，含备份文件一并提示，不复刻原版残留明文备份问题）。
- 版本单一源校验进 CI（package.json / crate / health 三处一致）。

验收：
- [ ] §2.4 全部 26 条端点前端流程逐条走通（或契约测试覆盖），与原版响应字段一致。
- [ ] 备份→删库→恢复→登录核对演练通过并留记录。
- [ ] Docker：`read_only`+`cap_drop ALL`+host 网络下扫描可用（真机或假设备）；镜像以版本 tag 引用可回滚。
- [ ] systemd 沙箱定稿：扫描（ping/ARP/ip）在沙箱下实测可用，`systemd-analyze security` 评分记录；关 IPv6 的机器上服务降级单栈可启动并有告警日志。
- [ ] 与原版差异清单（§2.2 删除项 + §3.3 部署差异 + F 系列修复）逐项经用户确认，无未声明的行为变更。

---

## 5. 新增功能准入（只写方法，不编造内容）

背景约束：用户已定「原版一致优先；AI 文档不要全按、只是看新增功能」。本轮**不引用、不猜测任何 AI 文档的具体内容**，不预填任何候选功能。以下仅为评估方法与准入标准，清单位置留空，待用户提供/确认候选后逐项填。

### 5.1 准入原则

1. **对等未完成前不准入**：阶段 3 验收（§4）通过之前，新增功能一律排队，不与对等工作混批——否则出问题分不清是重写回归还是新功能 bug。
2. **AI 文档仅为候选来源**：文档里出现 ≠ 要做。每项候选必须独立过 §5.2 评估，且**经用户明确确认**才进入排期；未确认项不写代码、不预留接口、不提前改 schema。
3. **不发明**：评估时只写候选的原始描述（用户确认版），不扩写、不联想衍生功能；描述不清的先问用户，不自行补全。
4. **可逆优先**：能用配置开关关闭、能随回滚一并退出的方案优先；涉及 DB schema 变更、设备协议新指令（写设备不可逆）的候选，门槛最高，需真机验证计划。

### 5.2 单项评估模板（每项候选填一份）

| 字段 | 要求 |
|---|---|
| 候选描述 | 用户确认的一句话描述 + 来源（用户口头/AI 文档条目编号等，只记出处不转述扩写） |
| 与原版关系 | 原版已有但损坏/未接线（如后端有 API 前端无入口）/ 原版完全没有，二选一并给出证据（文件:行号或「全仓无此功能」核查记录） |
| 用户价值 | 谁用、多频繁、不用会怎样；说不清的降优先级 |
| 影响面 | 前端页面/后端端点/DB schema/设备协议/部署，逐项标有无 |
| 风险 | 写设备不可逆、数据迁移、兼容旧版本回滚、安全暴露面，逐项说明 |
| 成本估算 | 人天区间 + 前置条件（如需真机、需样本数据） |
| 验证方式 | 怎么证明做对了（假设备/真机/契约测试），写不出验证方式的不准入 |
| 用户确认 | 确认日期与范围（做/不做/延后），无确认不排期 |

### 5.3 准入标准（全部满足才排期）

- [ ] 对等阶段已验收通过，或用户明确批准插队并接受回归定位成本。
- [ ] §5.2 模板填完且用户已确认范围。
- [ ] 有可执行的验证方式；涉及设备写操作的，有真机或等价流量验证路径。
- [ ] 回滚路径明确（开关关闭/版本回退/schema 降级三选一并写清）。
- [ ] 不破坏 §2.4 契约与原版数据兼容；破坏性的需单独批准并附迁移方案。

### 5.4 候选清单（留空）

| # | 候选 | 来源 | 评估状态 | 用户确认 | 排期 |
|---|---|---|---|---|---|
| — | （待用户提供/确认，本轮不预填） | — | — | — | — |

---

## 附：待用户拍板项（不阻塞阶段 0）

1. 页面 URL 保持 `/static/*`（对等默认）还是改根路径（§2.5）。
2. Delete 快捷键去掉（默认）还是改组合键保留（§2.3 F3）。
3. 密码载体 EnvironmentFile（默认，兼容 `BM*`）还是 LoadCredential（更干净，需后端配合）（§3.2）。
4. 部署目录名 `/opt/lvyou-smsweb` + 用户名 `lvyou`（模板现值）是否沿用原版 `board-manager` 命名以便运维习惯迁移。
5. 发布架构矩阵是否含 armv7（影响 CI 与 musl 交叉编译投入）。

---

## 6. 阶段 1 追加：Top 5 API 客户端契约与 UI 接入清单

- 登记日期：2026-12-14。依据：用户决定（`docs/roadmap.md` §1）+
  `docs/contract.md` §7 已定路由契约（B 路实现中）。
- 推送接收端/收件箱/事件中心 UI 属 v1.1（roadmap §3），本节不登记、
  阶段 1 不做占位页面冒充。
- **状态：接入清单先行登记，前端 Vue 迁移尚未开始**（迁移属后续阶段，
  见 roadmap §5 后续 B；本文件 §2.1「保留 Vue 整体迁移」策略不变）。
  本节函数签名为建议形态，字段以 contract §7 集成校准结果为准；
  不得据本节宣称 UI 已接入。

### 6.1 Top 5 API 客户端契约（endpoints 函数签名建议）

在原版 `api/endpoints.js`（§2.4 对等基线 25 函数）之外新增下列函数，
沿用同一 axios 实例（`withCredentials:true`、CSRF 双提交拦截器、
统一 `errText` 归一化）。签名为建议，命名与参数顺序迁移时可微调，
路径/方法/字段不得偏离 contract §7：

| 函数（建议） | 方法 路径 | 参数 | 返回（成功） |
|---|---|---|---|
| `hangupDevice(deviceId)` | `POST /api/tel/hangup` | `{deviceId}` | `{ok:true}` |
| `fetchWifiStore(id)` | `GET /api/devices/{id}/wifi/store` | — | 已存 WiFi 列表（无密码明文） |
| `deleteWifi(id, ssid)` | `POST /api/devices/{id}/wifi/delete` | `{ssid, confirm:true}` | `{ok:true}` |
| `restartDevice(id, expectedInstanceId)` | `POST /api/devices/{id}/restart` | `{confirm:true, expected_instance_id}` | `{ok:true}`（已下发语义） |
| `batchRestartDevices(deviceIds, expectedInstances)` | `POST /api/devices/batch/restart` | `{device_ids, confirm:true, expected_instances}` | `{results:[{id,ip,ok,error?}]}` |
| `restartSlot(id, slot, expectedInstanceId)` | `POST /api/devices/{id}/slot/{slot}/restart` | `{confirm:true, slot, expected_instance_id}` | `{ok:true}` |
| `batchRestartSlot(deviceIds, slot, expectedInstances)` | `POST /api/devices/batch/slot-restart` | `{device_ids, slot, confirm:true, expected_instances}` | `{results:[...]}` |
| `fetchDeviceStat(id)` | `GET /api/devices/{id}/stat` | — | 状态字段集 |
| `fetchDeviceCard(id, slot)` | `GET /api/devices/{id}/card?slot=` | slot∈{1,2} | 卡信息（ICCID/IMSI 已脱敏） |
| `pingDevice(id)` | `POST /api/devices/{id}/ping` | — | `{ok:true}` + lastSeen/派生状态（字段待校准） |
| `fetchHttpLogSwitch(id)` | `GET /api/devices/{id}/http-log/switch` | — | 开关状态 |
| `fetchHttpLogCount(id)` | `GET /api/devices/{id}/http-log/count` | — | 条数 |
| `fetchHttpLogEntry(id, index)` | `GET /api/devices/{id}/http-log/{index}` | — | 单条日志（已脱敏） |

`fetchDevicesPage` / `fetchDeviceDetail` 沿用 §2.4 签名；详情新增消费
`wifilist` 与 `wifi_error`（见 §6.3），列表消费派生 online/offline。

客户端统一约定（在 §2.4 约定之上追加）：

- **错误处理不假成功**：单台接口非 2xx 一律走 catch，展示后端
  `detail`（经 `errText` 归一化，含 422 数组形态），失败保留用户
  输入与弹窗状态，不清空、不关弹窗、不报成功（与 F7/契约 F-01
  同口径）。即使收到 200 也要查 `ok` 字段，`ok:false` 按失败处理
  （双保险，兼容联调期后端形态变化）。
- **确认弹窗语义**：需 confirm 的接口（WiFi 删除、单台/批量重启、
  单台/批量卡槽重启），前端必须先弹确认框，用户明确确认后才发
  `confirm:true`；取消不发请求。确认文案写清对象与后果（台数、
  slot、ssid、失联风险），批量确认显示台数且与实际发送的
  `device_ids` 集合一致（确认集=执行集，修 F-22 类问题）；表单/
  选择变更后旧确认失效，须重新确认。前端不得在无弹窗路径上
  自动补 `confirm:true`。
- **批量 results 展示**：批量重启/卡槽重启拿到 200 后逐台渲染
  results（成功/失败计数 + 失败台 id/ip/error 明细），部分失败
  保留弹窗与明细、不自动关闭；缺失 id 的显式失败项同样展示
  （「设备不存在」），不隐藏、不缩水。整批被拒（缺 confirm、
  超 64 台、空数组）走 catch 展示 `detail`。
- **超时**：重启/批量类长请求按端点放宽 axios timeout（§2.4 已定
  方向），批量 64 台错峰下发耗时以集成实测为准，前端 loading
  期间禁用重复提交，防双发。
- **敏感展示**：card 的 ICCID/IMSI、http-log 条目只展示后端返回的
  脱敏值，前端不缓存全文、不拼日志原文进 notice/console。

### 6.2 UI 接入清单（随 Vue 迁移落地，逐项验收）

- [ ] **挂机按钮**：拨号面板/通话状态区加「挂机」，调 `hangupDevice`；
  无确认弹窗（止损动作）；成功/失败均有可见提示，失败不假装已挂断。
- [ ] **WiFi 列表/删除**：设备详情展示 `wifilist`（真数据）；拉取失败
  展示 `wifi_error` 并区分「拉取失败」与「无已存 WiFi」，不展示空
  列表冒充。删除单条走确认弹窗，删当前连接热点时强提示失联风险；
  删除成功后刷新列表（回读确认，不本地假删）。
- [ ] **重启/卡槽重启确认**：单台（详情/行内）与批量（多选工具栏）
  入口齐备；确认弹窗含台数与后果（重启期间离线、卡槽重启断网
  片刻）；批量结果逐台明细展示（§6.1）；成功文案用「已下发」
  语义，不宣称设备已恢复，恢复以 ping/派生状态回绿为准。
- [ ] **stat/card 展示**：详情页展示 stat 字段与双卡 card 信息，
  ICCID/IMSI 脱敏原样展示；**禁止对设备列表逐台轮询 stat**
  （contract S1-10），stat 只在打开单台详情/手动刷新时拉。
- [ ] **http-log 查看器**：详情内只读查看：先查 switch/count，
  再按 index 分页/逐条拉取展示脱敏条目；无清空按钮（不做清单，
  roadmap §4）；index 越界/拉取失败展示 `detail`，不展示空白
  冒充无日志。
- [ ] **online 派生展示**：列表/统计卡的 online/offline 以后端
  lastSeen 300s 窗口派生为准，前端不自算、不缓存旧状态冒充；
  ping 按钮（单台）成功后刷新该台派生状态，失败明确提示且
  状态不翻绿。

### 6.3 仍属前端迁移阶段的标注（阶段 1 不宣称完成）

- **提示可见**（NoticeBar/Toast 挂 App 根，§1.5 F2 / §2.3 F2）与
  **快捷键不吞输入**（§1.5 F3 / §2.3 F3）仍是前端迁移阶段的修复
  项；阶段 1 后端与 mock 完成不等于这两项已修。Top 5 UI 验收
  （§6.2）以这两项落地为前提，否则失败提示不可见、假成功问题
  在 UI 层复活。
- 同理 §2.3 F1（401 递归）、F4（用户名透传）、F5（密码不 trim）、
  F6（会话恢复三态）、F8（删死代码）与 §2.2 删除清单（假趋势图/
  echarts、naive-ui、Google Fonts）均随迁移落地，阶段口径见
  roadmap §5 后续 B 与本文件 §4（阶段编号以 roadmap 为准，
  §4 的旧阶段划分在迁移立项时对齐更新）。

### 6.4 最小静态页验证说明（阶段 1 过渡验证，非前端交付）

阶段 1 若 A/B 路未做最小静态页，**不假装已做**：Top 5 的阶段 1
验收用 API 层验证替代，方法如下，证据留集成报告：

1. 起后端 + mock 设备 binary（开发用，`BMDEVALLOWLOOPBACK` 放行
   回环），登录拿 cookie + CSRF（curl `-c/-b` 保存 cookie jar，
   从 `board_mgr_csrf` cookie 读值填 `X-CSRF-Token` 头）。
2. 按 contract §7 逐条 curl：成功路径、缺 confirm 拒绝、缺失 id
   批量显式失败、设备失败真实状态码、card/http-log 脱敏、
   ping 后列表派生状态变化、detail `wifi_error` 分支。
3. 浏览器侧仅验证 SPA fallback 与占位页/health 可达，不验证
   Top 5 UI（无 UI 可验）；UI 验证推迟到 §6.2 清单随迁移执行。

若集成时已有最小静态页，则在此回填其路径、覆盖的接口与验证
结果，并明确其为过渡页、随 Vue 迁移替换。

## 7. 阶段 2 前端契约变更清单（阶段3迁移必须接入）

1. WiFi 批量：preview 响应取 `preview_id`，执行请求必须回传且
   device_ids/ssid/pwd 与确认集一致，否则 400。
2. 批量配置：preview/preset preview 取 `preview_id` 回传 write；
   无 preview_id 400、快照不一致 409；read 默认打码，编辑流需
   reveal+confirm 或改走预览；write 结果含 rollback/rolled_back/snapshot_id，
   UI 必须如实展示回滚结果，不得只看 HTTP 200。
3. OTA upgrade 必须 `confirm:true`；结果 status=unknown/pending
   表示未确认，不得显示成功或失败定论。
4. 短信：建议带 `client_request_id`（UUID）防重复；同文重发
   5s 窗口会被防重复拦截，UI 需提示；失败为真实状态码+detail，
   保留输入可重试（修假成功）。
5. 扫描：status 真实计数 total/probed/found/failed；新增 cancel；
   公网/IPv6/超大网段 400 文案直接展示。
6. 新增 GET /api/audit（分页/过滤）可做审计页；health.version
   为版本单一事实源，设置页改读之（修 5.1/5.2 不一致）。
7. 批量上限统一 64，UI 选择集超限提前拦截；逐台 results
   缺失设备显式失败，确认弹窗集合必须=执行集合。

## 8. 阶段 3 落地回填（2026-12-14）

§2.2 删除清单、§2.3 F1-F8、§2.5/§2.6 嵌入与缓存、§6.2 Top5 UI、
§7 阶段2契约 UI 已全部落地并经前端 build + cargo test 101 +
mock 冒烟验证（浏览器实测未做，本机无浏览器）。Dashboard chunk
509kB→61.47kB（gzip 174→21.65kB）。URL 保持 /static/*、Delete
快捷键已删（§2.3 默认）。部署 install/systemd 已临时前缀实测，
Docker 未实跑。详见阶段3报告。
