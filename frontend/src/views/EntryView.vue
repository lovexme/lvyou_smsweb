<script setup>
import { ref, watch, defineAsyncComponent } from 'vue'
import { useAuthStore } from '../stores'
import { getSetupStatus } from '../api/setup'
import LoginView from './LoginView.vue'

const SetupView = defineAsyncComponent(() => import('./SetupView.vue'))
const auth = useAuthStore()
const setup = ref(null)
const checking = ref(false)
const unavailable = ref(false)
const attempts = ref(0)

// 只有服务明确确认新装，才展示初始化界面。旧版、离线恢复和已有账户可正常登录。
watch([() => auth.status, attempts], async ([status], _, onCleanup) => {
  if (status !== 'guest') return
  let current = true
  onCleanup(() => { current = false })
  checking.value = true
  unavailable.value = false
  try {
    const result = await getSetupStatus()
    if (current) setup.value = result.required ? result : null
  } catch (e) {
    if (current) unavailable.value = ![401, 404].includes(e.response?.status)
  } finally {
    if (current) checking.value = false
  }
}, { immediate: true })
</script>

<template>
  <!-- 路由过渡绑定稳定的根节点，异步加载向导时避免残留透明的淡入状态。 -->
  <div class="entry-view">
    <div v-if="checking" class="login-container" role="status">
      <span class="spinner" aria-label="正在检查服务状态"></span>
    </div>
    <SetupView v-else-if="setup" :version="setup.version" @closed="setup = null" />
    <LoginView v-else>
      <div v-if="unavailable" class="setup-retry" role="status">
        <span>暂时无法检查首次设置，已有账户可直接登录。</span>
        <button type="button" @click="attempts++">重试</button>
      </div>
    </LoginView>
  </div>
</template>

<style scoped>
.setup-retry { display: flex; align-items: center; gap: 10px; margin-bottom: 16px; font-size: 13px; text-align: left; color: var(--text-secondary); }
.setup-retry button { flex: none; padding: 8px; border: none; background: none; color: var(--primary); cursor: pointer; }
</style>
