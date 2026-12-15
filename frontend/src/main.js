import { createApp } from 'vue'
import { createPinia } from 'pinia'
import App from './App.vue'
import router, { setAuthStore } from './router'
import { useAuthStore } from './stores'
import { setUnauthorizedHandler } from './api/client'
import { loadTheme } from './composables/useTheme'
import './styles/app.css'
import './styles/workspace.css'
import './styles/modern.css'
import './styles/classic-cards.css'

const app = createApp(App)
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

app.use(router)

// 首帧前定主题，避免浅色刷新闪深色
loadTheme()
// 不阻塞首屏启动会话探活；路由守卫会 await 同一单飞 Promise（F6）
authStore.restore()

app.mount('#app')
