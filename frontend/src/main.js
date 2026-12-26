import { modalFocus } from './utils/modalFocus'
import { createApp } from 'vue'
import { createPinia } from 'pinia'
import App from './App.vue'
import router, { setAuthStore } from './router'
import { useAuthStore } from './stores'
import { setUnauthorizedHandler } from './api/client'
import { LOGOUT_PENDING_KEY } from './api/auth'
import { loadTheme } from './composables/useTheme'
import './styles/app.css'

const app = createApp(App)
app.directive('modal-focus', modalFocus)
const pinia = createPinia()
app.use(pinia)

const authStore = useAuthStore()
setAuthStore(authStore)

// F1：401（已排除 login/logout/me/change-password）同步置 guest、
// 清数据并跳登录；已在 guest/登录页时不重复动作。
setUnauthorizedHandler(() => {
  const transitioned = authStore.handleUnauthorized()
  if (transitioned && router.currentRoute.value.path !== '/login') {
    router.push('/login')
  }
})

// Synchronize logout intent across tabs sharing the same origin. An event
// affects only its bound session; the store re-reads authoritative storage.
window.addEventListener('storage', event => {
  if (event.key !== LOGOUT_PENDING_KEY && event.key !== null) return
  if (authStore.handleLogoutStorageChange() && router.currentRoute.value.path !== '/login') {
    router.push('/login')
  }
})

app.use(router)

// 首帧前定主题，避免浅色刷新闪深色
loadTheme()
// 不阻塞首屏启动会话探活；路由守卫会 await 同一单飞 Promise（F6）
authStore.restore()

app.mount('#app')
