import { useLayout } from '../composables/useLayout'
import { createRouter, createWebHistory } from 'vue-router'

const routes = [
  {
    path: '/',
    redirect: () => useLayout().mode === 'modern' ? '/operations' : '/dashboard'
  },
  {
    path: '/login',
    name: 'Login',
    component: () => import('../views/LoginView.vue')
  },
  {
    path: '/dashboard',
    name: 'Dashboard',
    component: () => import('../views/DashboardView.vue'),
    meta: { requiresAuth: true }
  },
  {
    path: '/numbers',
    name: 'Numbers',
    component: () => import('../views/NumbersView.vue'),
    meta: { requiresAuth: true }
  },
  {
    path: '/settings',
    name: 'Settings',
    component: () => import('../views/SettingsView.vue'),
    meta: { requiresAuth: true }
  },
  {
    // v1.2 B 路：短信收件箱
    path: '/inbox',
    name: 'Inbox',
    component: () => import('../views/InboxView.vue'),
    meta: { requiresAuth: true }
  },
  {
    // v1.2 C 路：事件中心
    path: '/events',
    name: 'Events',
    component: () => import('../views/EventsView.vue'),
    meta: { requiresAuth: true }
  },
  {
    // v1.2 D 路：推送接入向导（只生成指引/预览，不自动改设备配置）
    path: '/push-setup',
    name: 'PushSetup',
    component: () => import('../views/PushSetupView.vue'),
    meta: { requiresAuth: true }
  },
  {
    path: '/operations',
    name: 'Operations',
    component: () => import('../views/OperationsView.vue'),
    meta: { requiresAuth: true }
  },
  {
    // 深链兜底：未知前端路径回 dashboard，再由守卫判会话
    path: '/:pathMatch(.*)*',
    redirect: () => useLayout().mode === 'modern' ? '/operations' : '/dashboard'
  }
]

const router = createRouter({
  history: createWebHistory('/static/'),
  routes
})

let _authStore = null

export function setAuthStore(store) {
  _authStore = store
}

// F6：async 守卫。unknown 时 await 单飞 restore 再判定，刷新深链
// 不再被同步初值踢回登录（P0-5 前端半）；删 localStorage 死读。
// 已登录访问 /login 跳 dashboard；网络错误保持 unknown 时去登录页
// 带 reason=offline，登录页提供重新检测，不销毁会话。
router.beforeEach(async (to) => {
  const store = _authStore
  if (!store) {
    return to.meta.requiresAuth ? '/login' : true
  }
  if (to.path === '/login') {
    if (store.status === 'unknown' && to.query.reason !== 'offline') {
      await store.restore()
    }
    if (store.status === 'authed') return useLayout().mode === 'modern' ? '/operations' : '/dashboard'
    return true
  }
  if (to.meta.requiresAuth) {
    if (store.status === 'unknown') {
      await store.restore()
    }
    if (store.status === 'authed') return true
    if (store.status === 'unknown') {
      return { path: '/login', query: { reason: 'offline' } }
    }
    return '/login'
  }
  return true
})

export default router
