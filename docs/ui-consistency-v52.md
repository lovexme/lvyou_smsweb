# UI 一致性清单 v5.2（v1.2 D 路专项）

- 范围：Login / Dashboard（只读，C 路所有）/ Numbers / Settings /
  DetailModal / ConfigModal / WifiModal / OtaModal / ConfirmModal /
  PromptModal / MessagePanel / DeviceGrid / StatsGrid / Pagination /
  NoticeBar / AppHeader / `styles/app.css`，及新增 PushSetupView。
- 所有权：D 路只改 `app.css`、Login/Numbers/Settings、
  `components/*.vue`（除 EnhancedForwardModal，C 路）、router、AppHeader。
  Dashboard/Inbox/Events/EnhancedForward 未改，其发现列「未修」交 C/B 路。
- 验证方式：逐文件静态审查 + 前端逻辑测试 + `vite build`。
  **无浏览器截图**：本机 `which chromium chromium-browser google-chrome
  google-chrome-stable playwright` 均无结果（只有 node v24），
  未做 headless 截图核对，不冒充已实测视觉。移动端结论为 CSS 断点审查。

## 统一口径（本轮定版，后续页面照此）

| 面 | 口径 |
|---|---|
| 按钮层级 | primary=主动作蓝渐变（`btn-confirm/btn-check/btn-upgrade/empty-btn/login-button/header-btn.primary`，新代码可用 `btn-primary`）；secondary=取消/关闭/预览卡片底描边（`btn-cancel/btn-preview/header-btn/toolbar-btn`，新 `btn-secondary`）；danger=破坏性红（`danger-btn/btn-danger`）；ghost=行内次要（`btn-ghost`）。绿色只表成功结果，不作按钮主色 |
| 弹窗结构 | `modal-overlay > modal(.modal-sm 420/.modal-lg 580/.modal-xl 840) > modal-header(h3 标题 + modal-close ×，aria-label=关闭) > modal-body > modal-footer`；底部顺序恒为左取消/关闭、右主动作；`role=dialog aria-modal=true aria-label=<标题>`（Confirm 为 alertdialog） |
| 空状态 | `empty-state`（大）/ `empty-state compact`（表格/列表内）；文案区分「无数据」与「筛选无结果」，后者不提示扫描 |
| 加载态 | `loading-state` + `spinner`（currentColor）+ 进行中文案（…中...）；按钮 loading 时 disabled 且文案变进行中；不双份播报同一状态 |
| 状态色 | 成功绿 `--success`、失败/明确错误红 `--danger`、未确认/待办/警告黄 `--warning`、进行中/信息蓝 `--info(=--primary)`、未知/未拉取灰 `--text-muted`；徽标 `status-badge online/offline/warn/info/muted`；行内结果 `preview-status ok/warn/err`；文案 tone `tone-ok/warn/err/info` |
| 间距 | 页边距 `--space-page:24px`（移动 16px）`page-shell`；区块间距 18px；卡片内边距 22px（移动 16px）；弹窗 body gap 12px |
| 断点 | 768px 统计卡 4→2 列；640px 单列/弹窗收紧/导航换行。新增页面只用这两档，不自创断点 |
| disabled | 统一 `opacity:0.45; cursor:not-allowed`，hover 规则一律带 `:not(:disabled)` |
| 焦点 | 全局 `:focus-visible` 蓝描边；表单控件 `font:inherit` |

## 逐页发现与处理

### app.css（已修复）

- 发现：状态色缺 info 语义名、未确认无统一类；按钮类名按用途散生
  （btn-check/btn-upgrade/btn-send/empty-btn/login-button 同为 primary
  却无层级定义）；OTA 升级按钮绿色与「成功」语义冲突；
  `spinner` 白边在浅色/卡片背景不可见；按钮/输入框不继承正文字体；
  无 `:focus-visible`；`tab-bar` 重复 `display`；号码表 `overflow:hidden`
  移动端裁剪；多处 hover 用 `rgba(255,255,255,…)` 浅色主题不可见；
  `preview-status` 成功也蓝；disabled 透明度 0.35/0.4/0.5 三档；
  `modal-sm/btn-sm` 在组件 scoped 重复定义；无 reduced-motion。
- 已修复：新增 `--info/--info-glow/--on-primary/--focus-ring/--space-*`；
  按钮层级注释 + `btn-primary/secondary/danger/ghost/sm` 全局类；
  `btn-upgrade` 改 primary 蓝；spinner 改 currentColor + `spinner-sm`；
  控件字体继承 + focus-visible；tab-bar 去重；号码表横滚；
  hover 改 `var(--bg-card-hover)`；`preview-status.ok/warn/err`、
  `status-badge.warn/info/muted`、`tone-*`、`loading-state/state-error/
  state-warn/empty-state.compact/page-shell/sr-only`；
  disabled 全站 0.45；`modal-sm/btn-sm` 收归全局；
  640px 补页边距/弹窗/导航/表格；`prefers-reduced-motion`。
- 未修：`batch-cancel` 白字半透明底（深色批量条语境，浅色下对比待
  浏览器实测后定）；`--text-muted` 在浅色主题对比度偏低（改色影响全站，
  待视觉实测统一调，不凭静态猜）。

### AppHeader（已修复，含本轮导航）

- 发现：无全站导航（靠各页 tab-bar 跳转）；图标按钮只有 title 无
  aria-label；取消扫描 spinner 内联样式；刷新中无文案变化。
- 已修复：加主导航（设备/号码/收件箱[未读角标]/事件中心/推送接入，
  `router-link-active` 高亮）；角标调 `GET /api/inbox?page_size=1`
  取 `unread_count`，>99 显示 99+，失败静默且清旧角标；挂载与路由
  变化时刷新；图标按钮补 aria-label；spinner 用 `spinner-sm`；
  刷新 loading 文案「刷新中...」；新增 `showScan/showRefresh` prop
  供非设备页隐藏死按钮（默认全开，Dashboard/Numbers 行为不变）。

### LoginView（已修复）

- 发现：scoped 样式与 app.css `.login-*` 整段重复且已漂移
  （subtitle 颜色 muted vs secondary、disabled 0.5 vs 全局）；
  输入框无 label（仅 placeholder）。
- 已修复：删重复 scoped，只留离线提示补充，统一走 app.css；
  输入框加 `sr-only` label + id。空/错状态走全局 NoticeBar，
  离线未知态为 warn 黄，口径一致。

### DashboardView（只读，未修，交 C 路）

- 发现：① 重启结果弹窗底部单按钮用 `btn-confirm`「关闭」，与
  DetailModal 单按钮 `btn-cancel`「关闭」层级不一致；
  ② SIM/转发弹窗内嵌在本页而非 components，与 Wifi/Ota/Config
  组件化不一致（结构本身合规：标题/×/取消左主动作右）；
  ③ `preview-status` 成功项仍默认蓝（app.css 已备 `.ok`，本页未用）；
  ④ `.dashboard` 页边距自写 24px，未用 `page-shell`（数值一致）；
  ⑤ DeviceGrid 空状态未传 `emptyText`，筛选无结果仍提示扫描
  （组件已支持区分，调用方待接）。
- 未修理由：C 路所有权。建议 C 路：关闭按钮改 `btn-cancel`、
  成功项加 `preview-status ok`、筛选时传
  `empty-text="无符合筛选的设备" :show-empty-scan="false"`。

### NumbersView / NumbersTable（已修复）

- 发现：页边距自写；搜索/分组无 aria-label；tab 按钮
  `:class active:false/true` 写死形态；无卡徽标借 `offline` 红
  （无卡≠离线）；空状态大 padding 占满表格区；th 无 scope。
- 已修复：`page-shell`；aria-label；tab 静态 class + `aria-current`；
  无卡改 `status-badge warn`；空状态 `compact`；th `scope=col`。
  加载态：本页无独立 loading 展示（靠 AppHeader 刷新禁用），
  与 Dashboard 一致，未另造骨架屏。

### SettingsView（已修复）

- 发现：scoped 重复定义 `.header/.header-btn/.btn-sm` 与全局漂移
  （logout hover 等）；主题按钮 emoji 🌙/☀️ 与全站 SVG 图标不一致；
  审计首次加载无加载态（空表闪现）；审计分页/查询按钮被
  `btn-cancel{flex:1}` 拉满；移动端 settings-grid minmax(320px)
  小屏溢出。
- 已修复：删重复 scoped 走全局；主题按钮改纯文案 + `aria-pressed`；
  审计加 `loading-state`；分页/查询按钮 `flex:0 0 auto`；
  640px 单列 + 审计筛选纵排。改密主按钮 primary、审计刷新/查询
  secondary，层级合规；错误红、空记录灰文案合规。

### DetailModal（已修复）

- 发现：标题带 📋 emoji，其余弹窗无；无 dialog 语义；× 无
  aria-label；scoped `.btn-sm` 重复；未拉取/无 WiFi/拉取失败
  三态文案已区分（好），但颜色靠 scoped 类。
- 已修复：去 emoji；`role=dialog aria-modal aria-label`；
  × aria-label；删 scoped btn-sm。底部单「关闭」secondary，
  保存卡号 primary，删除/重启 danger-text，层级合规。
- 未修：`detail-error/detail-hint` scoped 类与全局
  `state-error/hint` 近义，保留以免大面积改模板，颜色已同源变量。

### ConfigModal（已修复）

- 发现：无 `modal-footer`，各步按钮在 body 内 `config-btn-row`
  （顺序仍左次右主）；无 dialog 语义；设备行展开是 div 点击，
  键盘不可达；状态徽标 ok/warn/err/info 已齐（好）。
- 已修复：dialog 语义；× aria-label；展开行 `role=button
  tabindex=0 aria-expanded` + Enter/Space。
- 未修：不强行加 modal-footer——四步流每步按钮集不同，
  body 内按钮行是合理形态，顺序与层级已合规（写入 danger、
  预览 secondary、返回 secondary）。

### WifiModal（已修复）

- 发现：无 dialog 语义；SSID 输入无 aria-label；预览/执行成功
  状态蓝、失败靠 scoped `preview-error`；预览失效提示无 role。
- 已修复：dialog 语义；aria-label；成功 `preview-status ok`、
  失败 `preview-status err`；失效提示 `role=status` 黄字。
  底部取消/预览/确认执行三级顺序合规，未预览时主按钮禁用
  文案「先预览后执行」合规。

### OtaModal（已修复）

- 发现：检查中同时显示「正在检查...」按钮与「正在检查版本...」
  区块，双份加载文案；未检查时底部已有禁用「升级（0 台）」；
  无 dialog 语义。未确认黄、失败红、可升级绿文案已分（好）。
- 已修复：检查中只显示 loading 区块（spinner+文案）；
  升级按钮检查出结果后才出现；dialog 语义；× aria-label。
  升级按钮颜色随 app.css 改 primary（绿保留给「可升级/已升级确认」结果）。

### ConfirmModal / PromptModal（已修复）

- 发现：danger 确认也自动聚焦主按钮，Enter 即触发破坏性动作；
  × 无 aria-label；Prompt label 未关联 input；scoped `.modal-sm` 重复。
- 已修复：danger 时焦点给「取消」，普通确认给主按钮；
  × aria-label；label `for` + input `id`；删 scoped modal-sm。
  Esc 取消、IME Enter 不误提交等既有行为未动。

### MessagePanel（已修复）

- 发现：短信「结果未确认」与「明确失败」同为黄框，语义混；
  mode tabs 无 tab 语义。拨号状态 tone ok/warn/err/info 已齐（好）。
- 已修复：未确认黄框、明确失败红框；tabs 加
  `role=tablist/tab aria-selected`。发送/拨号 primary、
  挂机 danger 描边、再次发送 warn 描边，层级合规。

### DeviceGrid（已修复）

- 发现：空状态恒「暂无设备，请先扫描」，筛选无结果误导；
  复选框 div 点击键盘不可达；卡1/卡2重启 hover 蓝，
  与整机重启红、DetailModal 重启 danger-text 不一致。
- 已修复：新增 `emptyText/showEmptyScan` prop（缺省原行为，
  Dashboard 待 C 路接筛选文案，见上）；复选框改 button +
  `aria-pressed/aria-label`；卡槽重启加 danger。
  在线绿/离线红徽标、卡片操作 ghost 层级合规。

### StatsGrid（已修复）

- 发现：scoped 与 app.css 统计卡整段重复（双份维护已漂移风险）。
- 已修复：删重复 scoped，只留 `.stat-info`，统一走 app.css。
  四卡颜色在线绿/离线红/设备蓝/SIM 黄与状态口径一致；
  768px 2 列断点保留在 app.css。

### Pagination（已修复）

- 发现：页码按钮 hover 整块变蓝，与 toolbar/header 次要按钮
  hover 形态不一致；disabled 0.35 独一档；无 nav 语义。
- 已修复：hover 改卡片底+描边（当前页仍 primary 实心）；
  disabled 0.45；`nav aria-label=分页`。

### NoticeBar（已修复）

- 发现：err 与 ok 同为 `role=status aria-live=polite`，
  错误播报优先级不足；长文本可能挤压关闭按钮（app.css 已修）。
- 已修复：err 用 `role=alert aria-live=assertive`，其余 polite。
  ok 绿/err 红/warn 黄/info 蓝与状态口径一致，自动消失时长未动。

### PushSetupView（新增，按口径落地）

- 状态徽标 ok/warn/err/info 四态；加载 `loading-state`、
  失败 `state-error` 保留旧结果并明示；主按钮（复制为 secondary、
  禁用的一键下发为 primary 禁用态并说明原因）；警告区黄边框；
  移动端表单纵排。密钥不展示、不落 localStorage。

## 未修汇总（需他人/后续）

1. Dashboard 五项（C 路，见上）。
2. Inbox/Events/EnhancedForward（B/C 路）未审查其内部一致性，
   建议按本文口径表自查：按钮层级、空/加载/错误三态、
   未确认黄、弹窗结构、640/768 断点。
3. 浅色主题对比度（text-muted、batch-cancel）待有浏览器后实测截图定版。
4. CustomSelect/SenderSelect 下拉选项 hover/选中色已用变量，
   与 filter-select 原生下拉形态不同（功能差异：服务端搜索），
   不强行统一；SenderSelect 空/错/加载三态文案合规，未改。
