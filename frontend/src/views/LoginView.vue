<template>
  <div class="login-container">
    <div class="login-box">
      <img class="login-icon" src="../assets/lvyou.svg" alt="" width="64" height="64" />
      <h1 class="login-title">绿邮控制台</h1>
      <p class="login-subtitle">请输入 UI 密码登录系统</p>
      <slot />
      <!-- F6：网络错误时会话状态未知（未销毁），提供重新检测 -->
      <div v-if="sessionUnknown" class="login-offline" role="status">
        <span>无法确认会话状态（网络异常），会话未被清除。</span>
        <button type="button" class="login-retry" :disabled="checking || loading" @click="recheck">
          {{ checking ? '检测中…' : '重新检测' }}
        </button>
      </div>
      <div v-if="authStore.logoutPending" class="login-offline" role="status">
        <span>{{ authStore.canRetryLogout ? '服务器会话尚未确认注销，请重试退出。' : '旧会话注销未确认，请重新登录。' }}</span>
        <button v-if="authStore.canRetryLogout" type="button" class="login-retry" :disabled="checking || loading" @click="retryLogout">重试退出</button>
      </div>
      <form class="login-form" @submit.prevent="handleLogin">
        <!-- F5：密码不 trim，首尾空格原样提交 -->
        <label class="sr-only" for="login-password">密码</label>
        <input
          id="login-password" ref="passwordField" :readonly="loading"
          v-model="password"
          class="login-input" aria-required="true"
          type="password"
          placeholder="请输入 UI 密码"
          autocomplete="current-password"
        />
        <button type="submit" class="login-button" :aria-busy="loading" :disabled="loading || checking">
          <span v-if="loading" class="login-loading"><span class="spinner"></span> 验证中…</span>
          <span v-else>登 录</span>
        </button>
      </form>
      <!-- 提示统一走 App 根 NoticeBar（F2），此处不再重复渲染 -->
    </div>
  </div>
</template>

<script setup>
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { storeToRefs } from 'pinia'
import { useAuthStore, useNoticeStore } from '../stores'

const router = useRouter()
const route = useRoute()
const authStore = useAuthStore()
const notice = useNoticeStore()
const { status } = storeToRefs(authStore)

const passwordField = ref(null)
const password = ref('')
const loading = ref(false)
const checking = ref(false)

const sessionUnknown = computed(
  () => status.value === 'unknown' && route.query.reason === 'offline'
)

async function recheck() {
  checking.value = true
  try {
    if (await authStore.restore(true)) {
      router.push('/dashboard')
    }
  } finally {
    checking.value = false
  }
}

async function retryLogout() {
  if (checking.value || loading.value) return
  checking.value = true
  try {
    await authStore.logout(true, true)
  } finally {
    checking.value = false
  }
}

async function handleLogin() {
  if (loading.value || checking.value) return
  if (!password.value) {
    notice.set('请输入 UI 密码', 'err')
    passwordField.value?.focus()
    return
  }
  loading.value = true
  try {
    // 密码原样透传不 trim；失败保留输入不清空（F5/F7）
    const ok = await authStore.login(password.value)
    if (ok) {
      password.value = ''
      await router.push('/dashboard')
    } else if (document.activeElement === document.body || document.activeElement === passwordField.value) {
      passwordField.value?.focus()
    }
  } finally {
    loading.value = false
  }
}

onMounted(async () => {
  // 直达 /login 且状态未知时探活一次；已登录由守卫跳 dashboard，
  // 这里兜底处理探活后变 authed 的情况。offline 原因不自动重试，
  // 等用户点重新检测，避免对已确认的网络故障连环探活。
  if (status.value === 'unknown' && route.query.reason !== 'offline') {
    if (await authStore.restore()) {
      router.push('/dashboard')
    }
  }
})
</script>

<style scoped>
/* 登录框样式统一在 app.css（.login-*），此处只留离线提示补充 */
.login-loading { display: inline-flex; align-items: center; gap: 8px; }
.login-offline {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 16px;
  padding: 10px 14px;
  border-radius: var(--radius-md);
  font-size: 13px;
  text-align: left;
  background: var(--warning-glow);
  color: var(--warning);
}
</style>
