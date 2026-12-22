<script setup>
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { useAuthStore } from '../stores'
import { useNoticeStore } from '../stores/notice'
import { useTheme } from '../composables/useTheme'
import { completeSetup, getSetupStatus, inspectSetup } from '../api/setup'
import { errText } from '../api/client'
import { passwordFeedback, setupModeLabel } from '../utils/setup'
import AppIcon from '../components/AppIcon.vue'
import SetupAccess from '../components/SetupAccess.vue'
import SetupPort from '../components/SetupPort.vue'
import SetupDiagnostics from '../components/SetupDiagnostics.vue'

const props = defineProps({ version: { type: String, default: '' }, codeRequired: { type: Boolean, default: true }, mode: { type: String, default: null } })
const emit = defineEmits(['closed', 'recheck'])
const auth = useAuthStore()
const notice = useNoticeStore()
const { isDark, toggleTheme } = useTheme()
const themeTitle = computed(() => isDark.value ? '切换到浅色模式' : '切换到深色模式')
const deployment = ref(null)
const account = ref('')
const password = ref('')
const confirm = ref('')
const reveal = ref(false)
const revealConfirm = ref(false)
const message = ref('')
const diagnosticWarning = ref('')
const action = ref('')
const busy = computed(() => !!action.value)
const blocked = computed(() => deployment.value?.checks?.dbWritable === false)
const feedback = computed(() => passwordFeedback(password.value))
const passwordField = ref(null)
const confirmField = ref(null)
const formTitle = ref(null)
const warning = ref(null)
const lanDenied = ref(false)
const modeLabel = computed(() => setupModeLabel(props.mode))
const setupHint = '请使用当前管理台地址重新打开设置页面后重试。'
// 仅当前页面持有，不写入路由、Pinia 或浏览器存储。
let verifiedCode = ''
let active = true

function clearCredentials() {
  password.value = confirm.value = verifiedCode = ''
  reveal.value = revealConfirm.value = false
}

function reset() {
  clearCredentials()
  account.value = ''
  deployment.value = null
  diagnosticWarning.value = ''
  message.value = ''
  window.scrollTo(0, 0)
}

function leaveForLogin(text) {
  clearCredentials()
  notice.set(text, 'info')
  emit('closed')
}

onBeforeUnmount(() => { active = false; clearCredentials() })
onMounted(() => {
  window.scrollTo(0, 0)
  if (!props.codeRequired) inspect()
})

async function inspect(value) {
  if (busy.value) return
  const refresh = !!deployment.value
  action.value = refresh ? 'refresh' : 'verify'
  message.value = ''
  lanDenied.value = false
  try {
    const result = await inspectSetup(value)
    if (!active) return
    verifiedCode = value ?? ''
    deployment.value = result.deployment
    diagnosticWarning.value = ''
    account.value = result.username
    if (!refresh) {
      await nextTick()
      window.scrollTo(0, 0)
      formTitle.value?.focus({ preventScroll: true })
    } else {
      notice.set('已重新检测部署环境', 'info')
    }
  } catch (e) {
    if (!active) return
    if (e.response?.status === 409) return leaveForLogin('此服务已完成初始化，请使用管理员账户登录。')
    if (e.response?.status === 403) {
      reset()
      if (!props.codeRequired) {
        lanDenied.value = true
        message.value = errText(e, setupHint)
        return
      }
    }
    message.value = errText(e, refresh ? '重新检测失败，仍显示上一次结果。' : '暂时无法验证，请检查服务连接后重试。')
    if (refresh && deployment.value) {
      diagnosticWarning.value = '重新检测失败，当前显示上一次检测结果。' + (message.value ? ' ' + message.value : '')
      message.value = ''
    }
  } finally {
    action.value = ''
  }
}

function refreshDiagnostics() {
  if (!props.codeRequired || verifiedCode) return inspect(verifiedCode)
}

async function finish() {
  if (busy.value || blocked.value || !deployment.value || (props.codeRequired && !verifiedCode)) return
  if (feedback.value.error) {
    message.value = feedback.value.error
    passwordField.value?.focus()
    return
  }
  if (password.value !== confirm.value) {
    message.value = confirm.value ? '两次输入的密码不一致。' : '请再次输入密码。'
    confirmField.value?.focus()
    return
  }
  action.value = 'finish'
  message.value = ''
  reveal.value = revealConfirm.value = false
  try {
    try {
      await completeSetup(verifiedCode, password.value)
    } catch (e) {
      if (!active) return
      const status = e.response?.status
      if (status === 403) {
        reset()
        lanDenied.value = !props.codeRequired
        message.value = props.codeRequired ? '设置码已失效，请读取最新的设置码并重新验证。' : errText(e, setupHint)
        return
      }
      // 响应丢失时先确认服务状态，不自动重发密码或覆盖另一窗口刚完成的设置。
      if (status !== 409) {
        const done = (!status || status >= 500) && await getSetupStatus().then(s => !s.required, () => false)
        if (!active) return
        if (!done) {
          message.value = errText(e, '暂时无法确认设置结果。请检查网络或刷新页面查看状态。')
          await nextTick()
          warning.value?.focus()
          return
        }
      }
    }
    if (!active) return
    clearCredentials()
    auth.uiUser = account.value
    // 只接收服务端写入的会话。浏览器不接受 Cookie 时退回常规登录。
    const signedIn = await auth.restore(true)
    if (!active) return
    if (!signedIn) return leaveForLogin('初始化已完成，请使用管理员密码登录。')
    notice.set('管理员账户已就绪', 'ok')
    // EntryView owns the post-authentication navigation. Avoid issuing a
    // competing router.replace while its lazy dashboard route is resolving.
  } finally {
    action.value = ''
  }
}
</script>

<template>
  <div class="setup-page">
    <div class="setup-shell">
      <header class="setup-header">
        <div class="brand">
          <img src="../assets/lvyou.svg" alt="" width="40" height="40" />
          <h1>绿邮控制台</h1>
          <span v-if="version" class="release">v{{ version }}</span>
        </div>
        <ol v-if="codeRequired" class="steps" aria-label="首次设置">
          <li :class="{ verified: deployment }" :aria-current="!deployment ? 'step' : undefined">
            <span><AppIcon v-if="deployment" name="check" :size="15"/><template v-else>1</template></span>验证权限
          </li>
          <li :aria-current="deployment ? 'step' : undefined"><span>2</span>设置密码</li>
        </ol>
        <button type="button" class="theme" :aria-label="themeTitle" :title="themeTitle" @click="toggleTheme">
          <AppIcon :name="isDark ? 'sun' : 'moon'"/>
        </button>
      </header>
      <main v-if="!deployment">
        <SetupAccess v-if="codeRequired" :busy="busy" :error="message" @verify="inspect" @dismiss="message = ''" />
        <section v-else class="account-card" aria-labelledby="setup-auto-title" :aria-busy="busy">
          <div class="account-head">
            <div class="mark"><AppIcon name="lock" :size="22"/></div>
            <div>
              <h2 id="setup-auto-title">首次设置</h2>
              <p>设置管理员密码后即可使用绿邮。</p>
              <p v-if="modeLabel" class="note">{{ modeLabel }}</p>
            </div>
          </div>
          <p v-if="busy" role="status"><span class="spinner spinner-sm" aria-hidden="true"></span> 正在检查部署环境…</p>
          <template v-else>
            <p v-if="message" class="error alert" role="alert">{{ message }}</p>
            <p v-if="lanDenied && mode === 'lan'" class="note">此实例保留内网首设保护。若为你管理且确认尚未初始化的实例，请核对部署配置；请勿删除数据库。</p>
            <button class="primary-action" type="button" @click="emit('recheck')">{{ lanDenied ? '检查访问状态' : '重新检查' }}</button>
          </template>
        </section>
      </main>
      <main v-else class="workbench">
        <section class="account-card" aria-labelledby="account-title">
          <div class="account-head">
            <div class="mark"><AppIcon name="lock" :size="22"/></div>
            <div>
              <h2 id="account-title" ref="formTitle" tabindex="-1">设置管理员密码</h2>
              <p>完成设置后自动进入设备管理。</p>
              <p v-if="modeLabel" class="note">{{ modeLabel }}</p>
              <p v-if="!codeRequired && mode !== 'lan'" class="note">请立即完成设置。初始化前，任何能访问面板的人都可能先设置管理员密码。</p>
            </div>
          </div>
          <form id="setup-form" novalidate @submit.prevent="finish">
            <div class="identity">
              <label for="setup-account">管理员账户</label>
              <input id="setup-account" type="text" readonly autocomplete="username" :value="account" :title="account"/>
            </div>
            <div>
              <label for="setup-password">管理员密码</label>
              <div class="secret-field">
                <input id="setup-password" ref="passwordField" v-model="password" :type="reveal ? 'text' : 'password'"
                  :disabled="busy" placeholder="至少 8 个字符" autocomplete="new-password" required
                  aria-describedby="setup-rules" @input="message = ''" />
                <button type="button" class="reveal" :aria-label="reveal ? '隐藏管理员密码' : '显示管理员密码'"
                  :disabled="busy" @click="reveal = !reveal"><AppIcon :name="reveal ? 'hidden' : 'detail'" :size="19"/></button>
              </div>
              <div class="strength" :data-level="feedback.strength" aria-live="polite">
                <div><i v-for="n in 4" :key="n" :class="{ on: n <= feedback.strength }"></i></div>
                <span>{{ feedback.length ? '强度' + feedback.label : '密码强度' }}</span>
              </div>
              <p class="note" id="setup-rules">至少 8 个字符，建议混合字母、数字和符号。首尾空格会保留。</p>
            </div>
            <div>
              <label for="setup-confirm">确认密码</label>
              <div class="secret-field">
                <input id="setup-confirm" ref="confirmField" v-model="confirm" :type="revealConfirm ? 'text' : 'password'"
                  :disabled="busy" required placeholder="再次输入管理员密码" autocomplete="new-password"
                  aria-describedby="setup-match" @input="message = ''"/>
                <button type="button" class="reveal" :aria-label="revealConfirm ? '隐藏确认密码' : '显示确认密码'"
                  :disabled="busy" @click="revealConfirm = !revealConfirm"><AppIcon :name="revealConfirm ? 'hidden' : 'detail'" :size="19"/></button>
              </div>
              <p id="setup-match" class="note" aria-live="polite">
                <span v-if="confirm && password === confirm" class="matched">两次输入一致</span>
                <span v-else-if="confirm && !message" class="error">两次输入尚未一致</span>
              </p>
            </div>
            <p v-if="blocked || message" ref="warning" tabindex="-1" class="error alert" role="alert">
              {{ blocked ? '数据库暂时不可写，请修复存储权限后重新检测。' : message }}
            </p>
            <button id="btn-submit" class="primary-action" type="submit" :disabled="busy || blocked">
              <span v-if="action === 'finish'" class="spinner spinner-sm" aria-hidden="true"></span>
              {{ action === 'finish' ? '正在设置…' : '完成设置并登录' }}
              <AppIcon v-if="action !== 'finish'" name="arrow" :size="18"/>
            </button>
          </form>
          <SetupPort :deployment="deployment" />
        </section>
        <p v-if="diagnosticWarning" class="error alert" role="status">{{ diagnosticWarning }}</p>
        <SetupDiagnostics :deployment="deployment" :version="version" :busy="busy" @refresh="refreshDiagnostics" />
      </main>
    </div>
  </div>
</template>

<style src="../styles/setup.css"></style>
