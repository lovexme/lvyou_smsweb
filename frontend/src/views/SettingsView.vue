<template>
  <div class="page-shell">
    <header class="header">
      <div class="header-left">
        <button type="button" class="back-btn" aria-label="返回设备列表" @click="router.push('/dashboard')" title="返回">
          <AppIcon name="back" />
        </button>
        <div class="header-title">
          <h1>系统设置</h1>
        </div>
      </div>
      <div class="header-right">
        <button type="button" class="header-btn logout" @click="handleLogout"><AppIcon name="exit" :size="18" />退出</button>
      </div>
    </header>

    <div class="settings-grid">
      <div class="settings-card">
        <h3>外观</h3>
        <div class="setting-item">
          <div class="setting-info">
            <span class="setting-label">主题模式</span>
            <span class="setting-desc">切换深色/浅色主题</span>
          </div>
          <button type="button" class="theme-toggle" :aria-pressed="isDark" @click="toggleTheme">
            <span>{{ isDark ? '深色模式' : '浅色模式' }}</span>
          </button>
        </div>
      </div>

      <div class="settings-card">
        <h3>新短信通知</h3>
        <div class="setting-item">
          <div class="setting-info">
            <span class="setting-label">浏览器通知</span>
            <span class="setting-desc">收到新短信时弹出系统通知（需保持网页打开并允许通知）</span>
          </div>
          <button type="button" class="theme-toggle" :aria-pressed="smsNotifyOn" @click="toggleSmsNotify">
            <span>{{ smsNotifyOn ? '已开启' : '已关闭' }}</span>
          </button>
        </div>
        <p v-if="smsNotifyHelp" role="status" class="setting-desc">{{ smsNotifyHelp }}</p>
      </div>

      <div class="settings-card">
        <h3>修改密码</h3>
        <form class="password-form" :aria-busy="changingPassword" @submit.prevent="handleChangePassword">
          <input
            v-model="currentPassword" ref="currentPasswordField" :readonly="changingPassword" aria-label="当前密码"
            class="form-input"
            type="password" aria-required="true" aria-describedby="password-rules"
            placeholder="当前密码"
            autocomplete="current-password"
          />
          <input
            v-model="newPassword" ref="newPasswordField" :readonly="changingPassword" aria-label="新密码"
            class="form-input"
            type="password" aria-required="true" aria-describedby="password-rules"
            placeholder="新密码（至少 8 个字符）"
            autocomplete="new-password"
          />
          <input
            v-model="confirmPassword" ref="confirmPasswordField" :readonly="changingPassword" aria-label="再次输入新密码"
            class="form-input"
            type="password" aria-required="true" aria-describedby="password-rules"
            placeholder="再次输入新密码"
            autocomplete="new-password"
          />
          <p id="password-rules" class="setting-desc">新密码至少需要 8 个字符，首尾空格有效，不会被自动去除。修改成功后全部会话失效，需重新登录。</p>
          <button type="submit" class="btn-confirm" :disabled="changingPassword">
            {{ changingPassword ? '修改中…' : '修改密码' }}
          </button>
        </form>
      </div>

      <div class="settings-card">
        <h3>快捷键</h3>
        <div class="shortcuts-list">
          <div class="shortcut-item">
            <span class="shortcut-keys"><kbd>Ctrl</kbd>+<kbd>K</kbd></span>
            <span class="shortcut-desc">聚焦搜索框</span>
          </div>
          <div class="shortcut-item">
            <span class="shortcut-keys"><kbd>Space</kbd></span>
            <span class="shortcut-desc">全选/取消全选</span>
          </div>
          <div class="shortcut-item">
            <span class="shortcut-keys"><kbd>R</kbd></span>
            <span class="shortcut-desc">刷新设备列表</span>
          </div>
          <div class="shortcut-item">
            <span class="shortcut-keys"><kbd>Esc</kbd></span>
            <span class="shortcut-desc">关闭弹窗</span>
          </div>
        </div>
        <p class="setting-desc shortcuts-note">
          在输入框、弹窗打开或输入法组合输入时，快捷键不生效（Ctrl+K 除外）。批量删除请使用工具栏按钮，无 Delete 快捷键。
        </p>
      </div>

      <section class="settings-card">
        <div class="card-head"><h3>推送接入</h3><router-link class="toolbar-btn" to="/push-setup">接入向导</router-link></div>
        <p class="setting-desc">查看设备上报状态、生成接收地址。</p>
      </section>
      <section class="settings-card" aria-labelledby="probe-card-title">
        <h3 id="probe-card-title">在线探活</h3>
        <ProbePolicyCard />
      </section>

      <div class="settings-card about-card">
        <div class="card-head">
          <h3>关于与部署诊断</h3>
          <button v-if="!deployment?.checks" type="button" class="btn-cancel btn-sm" :disabled="diagnosticsLoading" @click="loadDiagnostics">
            {{ diagnosticsLoading ? '正在读取…' : '刷新诊断' }}
          </button>
        </div>
        <div class="about-info" :aria-busy="diagnosticsLoading">
          <p><strong>绿邮群控系统</strong></p>
          <p>版本：{{ versionText }}</p>
          <p v-if="healthStatus">服务状态：{{ healthStatus }}</p>
          <SetupDiagnostics v-if="deployment?.checks" :deployment="deployment" :version="versionText"
            :busy="diagnosticsLoading" @refresh="loadDiagnostics" />
          <template v-else-if="deployment">
            <p v-if="deployment.arch">运行架构：{{ deployment.arch }}</p>
            <p v-if="Number.isFinite(deployment.uptime_seconds)">服务已运行：{{ Math.floor(deployment.uptime_seconds / 3600) }} 小时 {{ Math.floor(deployment.uptime_seconds / 60) % 60 }} 分钟</p>
            <p>服务监听端口：{{ deployment.port }}</p>
            <DeploymentDiagnostics :deployment="deployment" />
          </template>
          <p v-else-if="deploymentError" class="setting-desc" role="status">暂时无法获取部署信息，请稍后刷新诊断。</p>
          <p>License: MIT</p>
        </div>
      </div>

      <!-- 审计查询放设置页内简单列表（不新建 AuditView/路由） -->
      <div class="settings-card audit-card">
        <div class="card-head">
          <h3>审计日志</h3>
          <button class="toolbar-btn" :disabled="auditLoading" @click="loadAudit(auditPage)">
            <AppIcon name="refresh" :size="16" />{{ auditLoading ? '刷新中…' : '刷新' }}
          </button>
        </div>
        <form class="audit-filter" @submit.prevent="searchAudit">
          <input
            v-model="auditAction" aria-label="筛选审计操作"
            class="form-input"
            type="text"
            placeholder="按 action 过滤（如 restart、login），留空为全部"
          />
          <button type="submit" class="btn-cancel" :disabled="auditLoading">查询</button>
        </form>
        <p v-if="auditLoading && auditItems.length === 0" class="loading-state" role="status">
          <span class="spinner" aria-hidden="true"></span> 正在加载审计日志...
        </p>
        <p v-else-if="auditError" class="list-error" role="alert">{{ auditError }}{{ auditItems.length ? "，以下为上次查询结果" : "" }}</p>
        <p v-else-if="!auditLoading && auditItems.length === 0" class="setting-desc" role="status">暂无审计记录</p>
        <div v-if="auditItems.length" class="audit-table-wrap" role="region" aria-label="审计日志列表" tabindex="0">
          <table class="audit-table">
            <thead>
              <tr>
                <th>时间</th>
                <th>用户</th>
                <th>动作</th>
                <th>设备</th>
                <th>来源 IP</th>
                <th>详情</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="item in auditItems" :key="item.id">
                <td class="mono">{{ formatTs(item.ts) }}</td>
                <td>{{ item.user || '-' }}</td>
                <td class="mono">{{ item.action }}</td>
                <td>{{ item.device_id ?? '-' }}</td>
                <td class="mono">{{ item.ip || '-' }}</td>
                <td class="audit-detail">{{ item.detail || '-' }}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <div class="audit-pager">
          <button class="toolbar-btn" :disabled="auditLoading || auditPage <= 1" @click="loadAudit(auditPage - 1)">上一页</button>
          <span class="setting-desc">第 {{ auditPage }} / {{ auditPages || 1 }} 页 · 共 {{ auditTotal }} 条</span>
          <button class="toolbar-btn" :disabled="auditLoading || auditPage >= auditPages" @click="loadAudit(auditPage + 1)">下一页</button>
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { formatTs } from '../utils/localTime'
import { validateAuditPage } from '../utils/responseContracts'
import { fetchVisiblePage } from '../utils/inbox54'
import AppIcon from '../components/AppIcon.vue'
import { onMounted, onUnmounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import { useAuthStore } from '../stores'
import DeploymentDiagnostics from '../components/DeploymentDiagnostics.vue'
import { confirmationError, passwordFeedback } from '../utils/setup'
import SetupDiagnostics from '../components/SetupDiagnostics.vue'
import ProbePolicyCard from '../components/ProbePolicyCard.vue'
import { useTheme } from '../composables/useTheme'
import { useNotice } from '../composables/useNotice'
import { api, ensureOk, errText, unwrap, requireOk, currentSessionGeneration } from '../api/client'
import { changePasswordApi } from '../api/endpoints'
import { healthDescription } from '../utils/setupDiagnostics'
import { healthApi } from '../api/endpoints'
import { loadSmsNotifyEnabled, saveSmsNotifyEnabled } from '../utils/smsNotify'
import { registerSessionReset } from '../utils/sessionReset'

const router = useRouter()
const authStore = useAuthStore()
const { setNotice } = useNotice()
const { isDark, toggleTheme } = useTheme()

// ---- 新短信浏览器通知（开关存本地；开启时申请通知权限）----
const smsNotifyOn = ref(loadSmsNotifyEnabled())
const smsNotifyHelp = ref('')
async function toggleSmsNotify() {
  smsNotifyHelp.value = ''
  if (smsNotifyOn.value) {
    saveSmsNotifyEnabled(false)
    smsNotifyOn.value = false
    return
  }
  try {
    if (typeof window === 'undefined' || !window.Notification) throw Error()
    const permission = window.Notification.permission === 'granted'
      ? 'granted'
      : await window.Notification.requestPermission()
    if (permission !== 'granted') {
      smsNotifyHelp.value = '未获得通知权限，请在浏览器站点设置中允许通知后重试。'
      return
    }
    saveSmsNotifyEnabled(true)
    smsNotifyOn.value = true
  } catch {
    smsNotifyHelp.value = '当前浏览器不支持通知（需 HTTPS 或 localhost 页面）。'
  }
}

async function handleLogout() {
  await authStore.logout(true)
  router.push('/login')
}

// ---- 改密：current/new/确认，≥8，密码不 trim（F5），失败保留输入（F7）----
const currentPassword = ref('')
const newPassword = ref('')
const confirmPassword = ref('')
const currentPasswordField = ref(null)
const newPasswordField = ref(null)
const confirmPasswordField = ref(null)
const changingPassword = ref(false)

async function handleChangePassword() {
  if (changingPassword.value) return
  if (currentPassword.value === '') {
    currentPasswordField.value?.focus()
    setNotice('请输入当前密码', 'err')
    return
  }
  const feedback = passwordFeedback(newPassword.value)
  if (feedback.error) {
    newPasswordField.value?.focus()
    setNotice(feedback.error, 'err')
    return
  }
  if (newPassword.value === currentPassword.value) {
    newPasswordField.value?.focus()
    setNotice('新密码不能与当前密码相同', 'err')
    return
  }
  if (newPassword.value !== confirmPassword.value) {
    confirmPasswordField.value?.focus()
    setNotice(confirmationError(newPassword.value, confirmPassword.value), 'err')
    return
  }
  changingPassword.value = true
  const generation = currentSessionGeneration()
  try {
    requireOk(unwrap(await changePasswordApi(currentPassword.value, newPassword.value)), '修改密码结果未确认')
    if (generation !== currentSessionGeneration()) return
    currentPassword.value = ''
    newPassword.value = ''
    confirmPassword.value = ''
    // 后端已吊销全部会话：本地同步失效并要求重登
    authStore.expireSession('密码已修改，请使用新密码重新登录')
    router.push('/login')
  } catch (e) {
    // 保留输入可修正重试；当前口令错 401 不会被拦截器误踢
    if (generation !== currentSessionGeneration()) return
    if (e.response?.status === 401) {
      // Wrong password and expired cookie both return 401. Only a session
      // check can distinguish them without relying on localized error text.
      await authStore.verifyCurrentSession()
      if (authStore.status === 'guest') {
        setNotice('登录已失效，请重新登录', 'err')
        await router.replace('/login')
        return
      }
      if (generation !== currentSessionGeneration()) return
      currentPasswordField.value?.focus()
    }
    setNotice(errText(e, '修改密码失败'), 'err')
  } finally {
    if (generation === currentSessionGeneration()) changingPassword.value = false
  }
}

// ---- 关于：版本以 health.version 为单一事实源（修 5.1/5.2 漂移）----
const versionText = ref('加载中...')
const healthStatus = ref('')

const deployment = ref(null)
const deploymentError = ref(false)
const diagnosticsLoading = ref(false)
let diagnosticsSeq = 0

async function loadDiagnostics() {
  if (diagnosticsLoading.value) return
  const seq = ++diagnosticsSeq
  diagnosticsLoading.value = true
  // 两项独立读取，旧服务没有部署接口时仍可显示健康状态。
  await Promise.all([loadHealth(seq), loadDeployment(seq)])
  if (seq === diagnosticsSeq) diagnosticsLoading.value = false
}

async function loadDeployment(seq) {
  try {
    const data = ensureOk(unwrap(await api.get('/api/deployment')), '读取部署信息失败')
    if (seq !== diagnosticsSeq) return
    deployment.value = data
    deploymentError.value = false
  } catch {
    if (seq !== diagnosticsSeq) return
    deployment.value = null
    deploymentError.value = true
  }
}

async function loadHealth(seq) {
  const response = await healthApi().catch(error => error?.response)
  if (seq !== diagnosticsSeq) return
  const result = healthDescription(response)
  versionText.value = result?.version ?? '未知（健康检查失败）'
  healthStatus.value = result?.status ?? '无法确认服务状态，请检查服务或代理连接'
}

// ---- 审计：GET /api/audit 分页简单列表 ----
const AUDIT_PAGE_SIZE = 20
const auditItems = ref([])
const auditTotal = ref(0)
const auditPage = ref(1)
const auditPages = ref(0)
const auditAction = ref('')
const auditLoading = ref(false)
const auditError = ref('')

let auditSeq = 0
async function loadAudit(page) {
  if (auditLoading.value) return
  const seq = ++auditSeq
  auditLoading.value = true
  auditError.value = ''
  try {
    const params = { page, page_size: AUDIT_PAGE_SIZE }
    const action = auditAction.value.trim()
    if (action) params.action = action
    const current = () => seq === auditSeq
    const result = await fetchVisiblePage(async query => {
      const response = await api.get('/api/audit', { params: query })
      return validateAuditPage(unwrap(response), query)
    }, params, current)
    if (!current() || !result) return
    auditItems.value = result.data.items
    auditTotal.value = result.data.total
    auditPage.value = result.page
    auditPages.value = result.data.pages
  } catch (e) {
    if (seq !== auditSeq) return
    // 失败保留上一页列表并展示 detail，不清空冒充无记录
    auditError.value = errText(e, '审计查询失败')
  } finally {
    if (seq === auditSeq) auditLoading.value = false
  }
}

function searchAudit() {
  loadAudit(1)
}

// P1-14：会话失效/登出清改密表单与审计缓存，密码不跨会话残留。
const _unregisterSessionReset = registerSessionReset(() => {
  auditSeq++
  diagnosticsSeq++
  deployment.value = null
  deploymentError.value = false
  diagnosticsLoading.value = false
  currentPassword.value = ''
  newPassword.value = ''
  confirmPassword.value = ''
  changingPassword.value = false
  auditItems.value = []
  auditTotal.value = 0
  auditPage.value = 1
  auditPages.value = 0
  auditAction.value = ''
  auditLoading.value = false
  auditError.value = ''
})
onUnmounted(_unregisterSessionReset)

onMounted(() => {
  // 会话判定归路由守卫（F6），此处不再 restore 后跳登录
  loadDiagnostics()
  loadAudit(1)
})
</script>

<style scoped>
/* header/header-btn 统一在 app.css，此处只留设置页补充 */
.back-btn {
  background: none;
  border: 1px solid var(--border);
  color: var(--text-primary);
  width: 36px;
  height: 36px;
  border-radius: var(--radius-md);
  cursor: pointer;
  display: flex;
  align-items: center;
  justify-content: center;
  transition: all var(--transition);
}
.back-btn:hover {
  background: var(--bg-card-hover);
  border-color: var(--border-light);
  transform: translateX(-2px);
}
.about-card { grid-column: 1 / -1; }
.settings-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(320px, 100%), 1fr)); gap: 20px; }
.settings-card {
  min-width: 0;
  background: var(--bg-card);
  border: 1px solid var(--border);
  border-radius: var(--radius-lg);
  padding: 24px;
}
.settings-card h3 { font-size: 16px; font-weight: 600; margin-bottom: 18px; padding-bottom: 12px; border-bottom: 1px solid var(--border); }
.setting-item { display: flex; justify-content: space-between; align-items: center; gap: 12px; flex-wrap: wrap; }
.setting-info { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
.setting-label, .settings-card :deep(.setting-label) { font-size: 14px; font-weight: 500; }
.setting-desc, .settings-card :deep(.setting-desc) { font-size: 12px; color: var(--text-muted); line-height: 1.6; }
.theme-toggle {
  display: flex;
  align-items: center;
  flex-shrink: 0;
  white-space: nowrap;
  gap: 8px;
  background: var(--bg-input);
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  padding: 10px 18px;
  color: var(--text-primary);
  cursor: pointer;
  font-size: 14px;
  font-weight: 500;
  transition: all var(--transition);
}
.theme-toggle:hover {
  border-color: var(--primary);
  background: var(--bg-card-hover);
}
.password-form { display: flex; flex-direction: column; gap: 12px; }
.password-form .btn-confirm { align-self: flex-start; flex: none; }
.shortcuts-list { display: flex; flex-direction: column; gap: 12px; }
.shortcut-item { display: flex; justify-content: space-between; align-items: center; gap: 12px; flex-wrap: wrap; padding: 8px 0; }
.shortcut-keys { display: flex; gap: 4px; align-items: center; flex-shrink: 0; white-space: nowrap; }
.shortcut-keys kbd {
  background: var(--bg-input);
  border: 1px solid var(--border);
  border-radius: 4px;
  padding: 3px 8px;
  font-size: 12px;
  font-family: ui-monospace, 'SF Mono', monospace;
  color: var(--text-primary);
}
.shortcut-desc { font-size: 13px; color: var(--text-secondary); }
.shortcuts-note { margin-top: 12px; }
.about-info { display: flex; flex-direction: column; gap: 8px; font-size: 14px; color: var(--text-secondary); overflow-wrap: anywhere; }
.about-info strong { color: var(--text-primary); font-size: 16px; }
.audit-card { grid-column: 1 / -1; }
.card-head { display: flex; justify-content: space-between; align-items: center; gap: 12px; margin-bottom: 18px; padding-bottom: 12px; border-bottom: 1px solid var(--border); }
.card-head h3 { flex: 1; margin-bottom: 0; padding-bottom: 0; border-bottom: none; }
.card-head .btn-sm { margin-left: 0; }
.audit-filter { display: flex; gap: 8px; margin-bottom: 14px; }
.audit-filter .form-input { flex: 1; min-width: 0; }
.audit-filter .btn-cancel { padding: 11px 18px; }
.audit-table-wrap { overflow-x: auto; max-width: 100%; -webkit-overflow-scrolling: touch; }
.audit-table { width: 100%; border-collapse: collapse; font-size: 13px; }
.audit-table th, .audit-table td {
  padding: 8px 10px;
  text-align: left;
  border-bottom: 1px solid var(--border);
  vertical-align: top;
  white-space: nowrap;
}
.audit-table td { max-width: 24em; overflow-wrap: anywhere; white-space: normal; }
.audit-table th { color: var(--text-muted); font-weight: 600; }
.audit-table td.audit-detail { white-space: normal; word-break: break-all; min-width: 180px; max-width: 280px; }
.audit-pager { display: flex; align-items: center; justify-content: space-between; gap: 10px 12px; margin-top: 14px; flex-wrap: wrap; }
.audit-filter .btn-cancel { flex: 0 0 auto; }
@media (max-width: 640px) {
  .header { flex-direction: row; align-items: center; }
  .back-btn { flex-shrink: 0; }
  .settings-grid { grid-template-columns: minmax(0, 1fr); }
  .settings-card { padding: 18px; }
  .audit-filter { flex-direction: column; }
  .audit-filter .form-input { flex: none; }
  .audit-pager .setting-desc { order: -1; flex-basis: 100%; }
  .audit-table th, .audit-table td { padding: 6px 8px; font-size: 12px; }
  .audit-table td.audit-detail { min-width: 160px; max-width: 240px; }
  .audit-pager .btn-sm { min-height: 36px; }
}
</style>
