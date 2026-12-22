<script setup>
import { ref, watch, defineAsyncComponent, shallowRef, h } from 'vue'
import { useAuthStore } from '../stores'
import { useRouter } from 'vue-router'
import { getSetupStatus } from '../api/setup'
import { setupRequiresCode } from '../utils/setup'
import LoginView from './LoginView.vue'

const SetupLoadError = {
  setup() {
    return () => h('div', { class: 'login-container', role: 'alert' }, [
      h('p', '首次设置页面未能加载。请检查连接后重试。'),
      h('button', { type: 'button', class: 'login-retry', onClick: retrySetupLoad }, '重试加载'),
      h('button', { type: 'button', class: 'login-retry', onClick: () => window.location.reload() }, '刷新页面')
    ])
  }
}
const SetupLoading = {
  setup: () => () => h('div', { class: 'login-container', role: 'status' }, '正在加载首次设置…')
}
function setupComponent() {
  return defineAsyncComponent({
    loader: () => import('./SetupView.vue'),
    loadingComponent: SetupLoading,
    errorComponent: SetupLoadError,
    timeout: 15000
  })
}
const setupView = shallowRef(setupComponent())
function retrySetupLoad() { setupView.value = setupComponent() }
const auth = useAuthStore()
const router = useRouter()
const setup = ref(null)
const checking = ref(false)
const unavailable = ref(false)
const attempts = ref(0)

// 只有服务明确确认新装，才展示初始化界面。旧版、离线恢复和已有密码可正常登录。
watch([() => auth.status, attempts], async ([status], _, onCleanup) => {
  // SetupView restores the freshly issued session before routing. Keep the
  // wizard mounted during that transition, rather than flashing the login
  // form and cancelling the child's in-flight completion on unmount.
  if (status === 'authed' && setup.value) {
    await router.replace('/dashboard')
    return
  }
  setup.value = null
  checking.value = false
  unavailable.value = false
  if (status !== 'guest') return
  let current = true
  onCleanup(() => { current = false })
  checking.value = true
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
    <component v-else-if="setup" :is="setupView" :version="setup.version" :code-required="setupRequiresCode(setup)" :mode="setup.mode" @recheck="attempts++" @closed="setup = null" />
    <LoginView v-else>
      <div v-if="unavailable" class="setup-retry" role="status">
        <span>暂时无法检查首次设置，已有 UI 密码可直接登录。</span>
        <button type="button" @click="attempts++">重试</button>
      </div>
    </LoginView>
  </div>
</template>

<style scoped>
.setup-retry { display: flex; align-items: center; gap: 10px; margin-bottom: 16px; font-size: 13px; text-align: left; color: var(--text-secondary); }
.setup-retry button { flex: none; padding: 8px; border: none; background: none; color: var(--primary); cursor: pointer; }
</style>
