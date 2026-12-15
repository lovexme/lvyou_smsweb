<template>
  <div class="login-container">
    <div class="login-box">
      <div class="login-icon" aria-hidden="true">
        <svg viewBox="0 0 24 24" fill="currentColor">
          <path d="M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm0 18c-4.42 0-8-3.58-8-8s3.58-8 8-8 8 3.58 8 8-3.58 8-8 8z" />
          <path d="M12 6a2 2 0 100 4 2 2 0 000-4zm-4 8a4 4 0 118 0v1H8v-1z" />
        </svg>
      </div>
      <h1 class="login-title">控制台</h1>
      <p class="login-subtitle">请输入用户名和密码登录系统</p>
      <!-- F6：网络错误时会话状态未知（未销毁），提供重新检测 -->
      <div v-if="sessionUnknown" class="login-offline" role="status">
        <span>无法确认会话状态（网络异常），会话未被清除。</span>
        <button type="button" class="login-retry" :disabled="checking" @click="recheck">
          {{ checking ? '检测中...' : '重新检测' }}
        </button>
      </div>
      <form class="login-form" @submit.prevent="handleLogin">
        <!-- F4：用户名输入框预填 admin 并透传（BMUIUSER 改名可登录） -->
        <label class="sr-only" for="login-username">用户名</label>
        <input
          id="login-username"
          v-model="username"
          class="login-input"
          type="text"
          placeholder="请输入用户名"
          autocomplete="username"
        />
        <!-- F5：密码不 trim，首尾空格原样提交 -->
        <label class="sr-only" for="login-password">密码</label>
        <input
          id="login-password"
          v-model="password"
          class="login-input"
          type="password"
          placeholder="请输入密码"
          autocomplete="current-password"
        />
        <button type="submit" class="login-button" :disabled="loading">
          <span v-if="loading" class="login-loading"><span class="spinner"></span> 验证中...</span>
          <span v-else>登 录</span>
        </button>
      </form>
      <!-- 提示统一走 App 根 NoticeBar（F2），此处不再重复渲染 -->
    </div>
  </div>
</template>

<script setup>
import { useLayout } from '../composables/useLayout'
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { storeToRefs } from 'pinia'
import { useAuthStore, useDevicesStore } from '../stores'

const router = useRouter()
const route = useRoute()
const authStore = useAuthStore()
const devicesStore = useDevicesStore()
const { status } = storeToRefs(authStore)

const username = ref(authStore.uiUser || 'admin')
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
      router.push(useLayout().mode === 'modern' ? '/operations' : '/dashboard')
    }
  } finally {
    checking.value = false
  }
}

async function handleLogin() {
  if (loading.value) return
  loading.value = true
  try {
    // 密码原样透传不 trim；失败保留输入不清空（F5/F7）
    const ok = await authStore.login(username.value, password.value)
    if (ok) {
      password.value = ''
      await devicesStore.refresh()
      router.push(useLayout().mode === 'modern' ? '/operations' : '/dashboard')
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
      router.push(useLayout().mode === 'modern' ? '/operations' : '/dashboard')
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
.login-retry {
  flex-shrink: 0;
  background: none;
  border: 1px solid currentColor;
  border-radius: var(--radius-md);
  padding: 4px 12px;
  color: inherit;
  cursor: pointer;
  font-size: 13px;
}
.login-retry:disabled { opacity: 0.45; cursor: not-allowed; }
</style>
