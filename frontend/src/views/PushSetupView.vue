<template>
  <div class="page-shell">
    <AppHeader
      :loading="loading"
      :is-dark="isDark"
      :show-scan="false"
      @refresh="loadStatus"
      @logout="handleLogout"
      @toggle-theme="toggleTheme"
      @open-settings="$router.push('/settings')"
    />

    <div class="page-head">
      <h2>推送接入向导</h2>
      <p class="page-desc">
        设备把短信/心跳等事件主动上报到本服务，落入
        <router-link to="/inbox">收件箱</router-link> 与
        <router-link to="/events">事件中心</router-link>。
        本页只生成指引与地址预览，<strong>不会自动修改任何设备配置</strong>。
      </p>
    </div>

    <!-- ① 接收端状态 -->
    <section class="panel" aria-labelledby="push-status-title">
      <div class="panel-head">
        <h3 id="push-status-title">1. 接收端状态</h3>
      </div>

      <div v-if="loading && !status" class="loading-state" role="status">
        <span class="spinner" aria-hidden="true"></span> 正在查询推送接收端状态...
      </div>
      <div v-else-if="error && !status" class="state-error" role="alert">
        <p>状态查询失败：{{ error }}</p>
        <p class="hint">后端未就绪或网络异常时会出现此提示；这不代表推送已启用或未启用，请修复后重新查询。</p>
      </div>
      <template v-else-if="status">
        <p :class="['status-line', 'tone-' + view.tone]" role="status">
          <span :class="['status-badge', badgeClass]">{{ view.title }}</span>
          <span>{{ view.detail }}</span>
        </p>
        <p v-if="error" class="state-error" role="alert">刷新失败（以下为上次结果）：{{ error }}</p>
        <div class="detail-grid push-grid">
          <div class="detail-item">
            <span class="detail-label">上报端点</span>
            <span class="mono break-all">{{ status.endpoint || '/api/push/device' }}</span>
          </div>
          <div class="detail-item">
            <span class="detail-label">路径密钥模板</span>
            <span class="mono break-all">{{ status.path_endpoint_template || '（服务端未返回）' }}</span>
          </div>
          <div class="detail-item">
            <span class="detail-label">心跳在线窗口</span>
            <span>{{ heartbeatText(status.heartbeat_window_secs) }}</span>
          </div>
          <div class="detail-item">
            <span class="detail-label">事件保留期</span>
            <span>{{ retentionText(status.retention_days) }}</span>
          </div>
          <div class="detail-item">
            <span class="detail-label">已接收事件</span>
            <span>{{ countText(status.event_count) }} 条</span>
          </div>
          <div class="detail-item">
            <span class="detail-label">收件箱未读</span>
            <span>{{ countText(status.inbox_unread) }} 条</span>
          </div>
          <div class="detail-item">
            <span class="detail-label">最近接收</span>
            <span>{{ formatTs(status.last_received_ts) }}</span>
          </div>
          <div class="detail-item">
            <span class="detail-label">密钥</span>
            <span>{{ status.secret_configured ? '已配置（不在页面展示）' : '未配置' }}</span>
          </div>
        </div>

        <div v-if="!status.secret_configured || !status.enabled" class="guide-box">
          <h4>服务端配置指引（BMPUSHSECRET）</h4>
          <ol>
            <li>请在 NAS 项目环境变量、Compose 的 <code>deploy/.env</code> 或 systemd 环境文件中设置至少 32 个字符的随机密钥。环境文件权限设为 0600。</li>
          </ol>
          <pre class="code-block">BMPUSHSECRET=&lt;在此填入强随机密钥，勿提交到仓库/勿发到聊天&gt;</pre>
          <ol start="2">
            <li>Docker 用户请保留原数据卷，在面板重新部署容器或执行 <code>docker compose up -d</code>，只点重启不会加载新环境变量。原生安装请重启服务。回到本页点「重新查询」确认密钥已配置。</li>
            <li>密钥只保存在服务端与设备侧配置里；本页不展示、不保存密钥，也不要把密钥填进本页任何输入框。</li>
          </ol>
        </div>
      </template>
    </section>

    <!-- 接入检测（自检，只读） -->
    <section class="panel" aria-labelledby="push-check-title">
      <div class="panel-head">
        <h3 id="push-check-title">接入检测（自检）</h3>
        <button type="button" class="toolbar-btn" :disabled="checking || !status" @click="runChecks">
          {{ checking ? '检测中…' : '开始检测' }}
        </button>
      </div>
      <p class="hint">按接收端状态逐项检查密钥、启用、上报端点、最近接收、事件与收件箱。只读检测，不会修改设备或服务端配置。</p>
      <p v-if="checkError" class="state-error" role="alert">{{ checkError }}</p>
      <template v-if="checkResult">
        <p :class="['status-line', checkResult.ok ? 'tone-ok' : 'tone-warn']" role="status">
          <span class="status-badge" :class="checkResult.ok ? 'online' : 'warn'">{{ checkResult.ok ? '检测通过' : '需要处理' }}</span>
          <span>{{ checkResult.passed }}/{{ checkResult.total }} 项通过</span>
        </p>
        <ul class="check-list">
          <li v-for="c in checkResult.checks" :key="c.key" :class="'check-' + c.level">
            <span class="check-mark" aria-hidden="true">{{ c.level === 'ok' ? '✓' : c.level === 'warn' ? '!' : '✗' }}</span>
            <span><strong>{{ c.label }}：</strong>{{ c.detail }}</span>
          </li>
        </ul>
      </template>
    </section>

    <!-- ② 二选一警告：先于生成地址，避免配完才发现冲突 -->
    <section class="panel panel-warn" aria-labelledby="push-choice-title">
      <h3 id="push-choice-title">2. 先确认：与第三方转发二选一</h3>
      <ul class="warn-list">
        <li>
          <strong>不能与现有第三方转发并行。</strong>
          设备 <code>setinf</code> 多个 URL 是轮询分流（一条消息只去其中一个地址），
          不是广播；同时填第三方与本服务会丢消息到一边，收件箱与第三方都会缺条。
        </li>
        <li>
          <strong>clean 简洁模板与标准字段解析互斥。</strong>
          若设备现用 clean 模板推送自定义文本，本服务无法按标准字段解析；
          接入本服务需切回标准字段推送，原第三方若依赖 clean 文本格式将受影响。
        </li>
        <li>
          出厂默认通常仅启用 501 短信推送；998 心跳、100 等消息需另开设备侧开关（见第 4 步，未真机验证）。
        </li>
      </ul>
      <p class="hint">结论：每台设备在「第三方转发」与「上报本服务」之间选一个，不要混填。切换前先记录原转发配置，以便回退。</p>
    </section>

    <!-- ③ 生成上报地址 -->
    <section class="panel" aria-labelledby="push-url-title">
      <h3 id="push-url-title">3. 生成设备上报地址</h3>
      <p class="hint">
        填设备能访问到的本服务内网 IP/域名与端口（不是公网地址）。
        密钥二选一：<strong>密钥请求头</strong>（推荐，密钥不进 URL）或
        <strong>路径 secret</strong>；只选一种在设备侧配置，不要两种都填。
      </p>
      <p class="hint">
        <strong>上报方法优先选 POST</strong>：设备侧若有 POST/GET 选项，
        选 POST（字段在请求体，不进 URL/日志）。本服务同时接受
        <strong>GET 形态</strong>上报（字段在查询串），设备只支持 GET 时
        也可接入；但 GET 的查询串可能被中间设备日志记录，且两种形态
        的真机字段细节<strong>待真机核对</strong>——接入后务必发测试短信，
        以「最近接收」更新、收件箱出现该短信为准，不要只看设备侧
        显示已配置就判定成功。
      </p>
      <div class="push-form">
        <label class="field">
          <span>服务器 IP / 域名</span>
          <input
            v-model="host"
            @change="splitHostPort"
            class="form-input"
            type="text"
            placeholder="如 192.168.1.10 或 nas.local"
            autocomplete="off"
            spellcheck="false"
          />
        </label>
        <label class="field field-port">
          <span>端口</span>
          <input
            v-model="port"
            class="form-input"
            type="number"
            min="1"
            max="65535"
            placeholder="如 8000"
            inputmode="numeric"
          />
        </label>
      </div>
      <p v-if="urlError" class="state-error" role="alert">{{ urlError }}</p>
      <p v-else-if="host && !isPrivate" class="state-warn" role="alert">
        警告：该地址看起来不是内网地址。推送接收端只许内网部署（见第 5 步），
        不要把上报地址指向公网域名/IP，也不要为此做端口映射。
      </p>

      <div v-if="headerUrl" class="url-box">
        <div class="url-head">
          <strong>方式 A：密钥请求头（推荐）</strong>
          <button type="button" class="toolbar-btn" @click="copyText(headerUrl, '上报地址')"><AppIcon name="copy" :size="16" />复制地址</button>
        </div>
        <code class="url-text">{{ headerUrl }}</code>
        <p class="hint">
          在设备侧把上报 URL 设为上面地址，并配置密钥请求头 <code>X-Push-Secret</code>（或 <code>Authorization: Bearer &lt;密钥&gt;</code>），
          值为服务端 <code>BMPUSHSECRET</code> 的值（本页不展示该值，请从服务端配置处取）。
          填错会被拒绝，届时看「最近接收」是否更新排查。
        </p>
      </div>

      <div v-if="pathUrl" class="url-box">
        <div class="url-head">
          <strong>方式 B：路径 secret</strong>
          <button type="button" class="toolbar-btn" @click="copyText(pathUrl, '路径模板')"><AppIcon name="copy" :size="16" />复制模板</button>
        </div>
        <code class="url-text">{{ pathUrl }}</code>
        <p class="hint">
          把 <code>&lt;密钥&gt;</code> 替换为 <code>BMPUSHSECRET</code> 的值后填入设备侧。
          注意：路径中的密钥可能出现在设备/中间设备日志里，安全性弱于请求头；
          复制出去的只是带占位符的模板，不含真实密钥。
        </p>
      </div>
    </section>

    <!-- ④ 开关下发 -->
    <section class="panel" aria-labelledby="push-switch-title">
      <h3 id="push-switch-title">4. 设备侧消息开关（手动）</h3>
      <ul class="warn-list">
        <li>501 短信推送出厂默认启用；998 心跳、100 等需在设备侧另开开关，开关下发接口<strong>尚未真机验证</strong>。</li>
        <li><strong>禁止自动改设备配置</strong>：本页仅生成接入指引，请在设备端手动配置。</li>
        <li>手动步骤：记录原转发配置 → 按第 2 步二选一 → 在设备侧填第 3 步地址与密钥（二选一），上报方法优先 POST、设备只支持 GET 时用 GET（真机待核）→ 按需开消息开关 → 发一条测试短信 → 回本页看「最近接收」与收件箱是否出现；未出现先核对方法（POST/GET）与密钥形态，再排查开关。</li>
      </ul>
    </section>

    <!-- ⑤ 心跳/保留/安全 -->
    <section class="panel" aria-labelledby="push-ops-title">
      <h3 id="push-ops-title">5. 心跳、保留期与内网安全清单</h3>
      <ul class="warn-list">
        <li>
          <strong>心跳与在线来源：</strong>设备 998 心跳（默认约 110 秒一报）只更新最近在线时间、不全量落库；
          在线判定窗口为 {{ status ? heartbeatText(status.heartbeat_window_secs) : '以服务端配置为准' }}，
          窗口内有心跳/上报判在线。没开 998 开关的设备，在线状态只能靠扫描/探活刷新，不能据此断定设备离线。
        </li>
        <li>
          <strong>保留期：</strong>事件/收件箱保留 {{ status ? retentionText(status.retention_days) : '以服务端配置为准' }}，
          超期由服务端清理；重要短信请另行留存，不要把收件箱当长期归档。
        </li>
        <li><strong>只内网部署：</strong>本服务与设备同内网；不做公网端口映射、不经公网反代暴露推送端点。推送无签名机制，公网暴露可被伪造 501 注入假验证码。</li>
        <li><strong>密钥保管：</strong><code>BMPUSHSECRET</code> 用强随机值，只放服务端 0600 环境文件与设备侧配置；不进仓库、聊天、截图。怀疑泄露立即轮换并同步改设备侧。</li>
        <li><strong>来源收紧：</strong>如服务端/防火墙支持，限制推送端点只接受设备网段来源；未登记设备上报应被拒绝。</li>
        <li><strong>切换可回退：</strong>改设备转发前记录原配置；切换后用测试短信验证，异常先恢复原转发，再排查本服务状态。</li>
      </ul>
    </section>
  </div>
</template>

<script setup>
import AppIcon from '../components/AppIcon.vue'
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { useRouter } from 'vue-router'

import AppHeader from '../components/AppHeader.vue'
import { fetchPushStatus } from '../api/push'
import { errText } from '../api/client'
import { useAuthStore, useNoticeStore } from '../stores'
import { useTheme } from '../composables/useTheme'
import { registerSessionReset } from '../utils/sessionReset'
import {
  buildDevicePushUrl,
  buildPathSecretUrl,
  countText,
  formatTs,
  heartbeatText,
  isLikelyPrivateHost,
  normalizeHostInput,
  pushStatusView,
  retentionText
} from '../utils/pushSetup'
import { pushDiagnostics } from '../utils/pushCheck'

const router = useRouter()
const authStore = useAuthStore()
const notice = useNoticeStore()
const { isDark, toggleTheme } = useTheme()

const status = ref(null)
const loading = ref(false)
const error = ref('')

// 接入检测（自检）：只读，重新拉一次状态再判定。
const checkResult = ref(null)
const checking = ref(false)
const checkError = ref('')
async function runChecks() {
  if (checking.value) return
  checking.value = true
  checkError.value = ''
  try {
    const data = await fetchPushStatus()
    status.value = data
    checkResult.value = pushDiagnostics(data)
  } catch (e) {
    checkResult.value = null
    checkError.value = errText(e, '接入检测失败')
  } finally {
    checking.value = false
  }
}

const view = computed(() => pushStatusView(status.value))
const badgeClass = computed(
  () => ({ ok: 'online', warn: 'warn', err: 'offline', info: 'info' })[view.value.tone] || 'info'
)

// 预填当前访问的 host/port（多半就是设备要上报的内网地址），
// 用户可改；不写入 localStorage（地址可能含内网拓扑，且无保存必要）。
const host = ref(typeof window !== 'undefined' ? window.location.hostname : '')
const port = ref(typeof window !== 'undefined' && window.location.port ? window.location.port : '')

function splitHostPort() {
  const parsed = normalizeHostInput(host.value)
  if (!parsed.ok) return
  host.value = parsed.host
  if (parsed.port !== null) port.value = String(parsed.port)
}

const headerResult = computed(() =>
  buildDevicePushUrl({ host: host.value, port: port.value, endpoint: status.value?.endpoint })
)
const pathResult = computed(() =>
  buildPathSecretUrl({
    host: host.value,
    port: port.value,
    pathTemplate: status.value?.path_endpoint_template
  })
)
const headerUrl = computed(() => (headerResult.value.ok ? headerResult.value.url : ''))
const pathUrl = computed(() => (pathResult.value.ok ? pathResult.value.url : ''))
const urlError = computed(() => {
  if (!host.value && !port.value) return ''
  return headerResult.value.ok ? '' : headerResult.value.error
})
const isPrivate = computed(() => isLikelyPrivateHost(host.value))

let loadSeq = 0
async function loadStatus() {
  if (loading.value) return
  const seq = ++loadSeq
  loading.value = true
  error.value = ''
  try {
    const data = await fetchPushStatus()
    if (seq !== loadSeq) return
    status.value = data
  } catch (e) {
    if (seq !== loadSeq) return
    // 失败保留上次结果并明示，不把旧状态冒充最新
    error.value = errText(e, '推送状态查询失败')
  } finally {
    if (seq === loadSeq) loading.value = false
  }
}

// P1-14：会话失效/登出清接收端状态与地址输入（内网拓扑不残留）。
const _unregisterSessionReset = registerSessionReset(() => {
  loadSeq++
  status.value = null
  loading.value = false
  error.value = ''
  checkResult.value = null
  checking.value = false
  checkError.value = ''
  host.value = ''
  port.value = ''
})
onUnmounted(_unregisterSessionReset)

async function copyText(text, label) {
  try {
    await navigator.clipboard.writeText(text)
    notice.set(`${label}已复制（不含真实密钥）`, 'ok')
  } catch {
    notice.set(`复制失败，请手动选中${label}复制`, 'warn')
  }
}

async function handleLogout() {
  await authStore.logout(true)
  router.push('/login')
}

onMounted(loadStatus)
</script>

<style scoped>
.page-head { margin-bottom: 18px; }
.page-head h2 { font-size: 18px; font-weight: 700; margin-bottom: 6px; }
.page-desc { color: var(--text-secondary); font-size: 14px; line-height: 1.7; }
.page-desc a { color: var(--primary); }
.panel {
  background: var(--bg-card);
  border: 1px solid var(--border);
  border-radius: var(--radius-lg);
  padding: 22px;
  margin-bottom: 18px;
}
.panel h3 { font-size: 16px; font-weight: 600; margin-bottom: 14px; }
.panel-warn { border-color: var(--warning); }
.panel-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
}
.panel-head h3 { margin-bottom: 0; }
.panel-head { margin-bottom: 14px; }
.status-line {
  display: flex;
  align-items: flex-start;
  gap: 12px;
  flex-wrap: wrap;
  font-size: 14px;
  line-height: 1.7;
  margin-bottom: 16px;
}
.push-grid { margin-bottom: 0; }
.guide-box {
  margin-top: 16px;
  padding: 16px;
  border: 1px solid var(--warning);
  border-radius: var(--radius-md);
  font-size: 14px;
  line-height: 1.7;
}
.guide-box h4 { font-size: 14px; margin-bottom: 8px; }
.guide-box ol { padding-left: 20px; }
.code-block {
  margin: 10px 0;
  padding: 12px 14px;
  background: var(--bg-input);
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  font-family: ui-monospace, 'SF Mono', monospace;
  font-size: 13px;
  overflow-x: auto;
  white-space: pre-wrap;
  word-break: break-all;
}
.warn-list { padding-left: 20px; font-size: 14px; line-height: 1.8; }
.warn-list code, .hint code { font-family: ui-monospace, 'SF Mono', monospace; font-size: 13px; }
.hint { color: var(--text-muted); font-size: 13px; line-height: 1.7; margin-top: 10px; }
.push-form { display: flex; gap: 12px; flex-wrap: wrap; margin-top: 14px; }
.field { display: flex; flex-direction: column; gap: 6px; flex: 1; min-width: 220px; font-size: 13px; color: var(--text-secondary); }
.field-port { flex: 0 0 160px; min-width: 140px; }
.url-box {
  margin-top: 16px;
  padding: 16px;
  background: var(--bg-input);
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
}
.url-head { display: flex; justify-content: space-between; align-items: center; gap: 12px; flex-wrap: wrap; margin-bottom: 8px; }
.url-text {
  display: block;
  font-family: ui-monospace, 'SF Mono', monospace;
  font-size: 14px;
  word-break: break-all;
  color: var(--primary);
}
.break-all { word-break: break-all; }
.check-list { list-style: none; margin: 12px 0 0; padding: 0; display: flex; flex-direction: column; gap: 8px; }
.check-list li { display: flex; gap: 10px; align-items: flex-start; font-size: 14px; line-height: 1.6; }
.check-mark { flex: none; width: 22px; height: 22px; border-radius: 50%; display: inline-flex; align-items: center; justify-content: center; font-size: 13px; font-weight: 700; color: #fff; }
.check-ok .check-mark { background: var(--success, #15803d); }
.check-warn .check-mark { background: var(--warning, #d97706); }
.check-fail .check-mark { background: var(--danger, #dc4949); }
@media (max-width: 640px) {
  .panel { padding: 16px; }
  .field, .field-port { flex: 1 1 100%; }
}
</style>
