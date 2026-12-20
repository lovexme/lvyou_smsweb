// 会话状态机（F1/F4/F5/F6）：
// - 三态 status: 'unknown' | 'authed' | 'guest'；authed 为兼容计算属性
// - restore 单飞：并发调用共享同一 Promise；只认 GET /api/me 结果，
//   401 -> guest，网络错误/5xx -> 保持 unknown 不销毁会话
// - 401 拦截在 api/client（排除 login/logout/me/change-password，
//   不发请求不递归），main.js 注册 handleUnauthorized 为回调
// - 失效/登出先同步置 guest + 清各 store 数据，再做异步/导航，
//   防重入、防陈旧数据残留
import { defineStore } from 'pinia'
import { computed, ref } from 'vue'

import { errText, ensureOk } from '../api/client'
import { checkAuth, clearStoredAuth } from '../api/auth'
import { loginApi, logoutApi } from '../api/endpoints'
import { useDevicesStore } from './devices'
import { useDialogStore } from './dialog'
import { useNoticeStore } from './notice'
import { useScanStore } from './scan'
import { runSessionResets } from '../utils/sessionReset'

// 模块级会话状态递增序号：防 restore() 的在途 checkAuth() 晚到时
// 覆盖其间发生的 login/logout/_becomeGuest/expireSession/handleUnauthorized。
let authSeq = 0

export const useAuthStore = defineStore('auth', () => {
  const status = ref('unknown')
  const authed = computed(() => status.value === 'authed')
  const username = ref('')
  const loading = ref(false)
  // F4：用户名可改（BMUIUSER 非 admin 时仍可登录），预填 admin
  const uiUser = ref('admin')
  const uiPass = ref('')

  let restorePromise = null
  let endingSession = false

  // P1-14 统一清理：401/登出/改密失效/restore 探活 401 全部经
  // _becomeGuest 走这里，同一套清理不分叉。
  // - Pinia store：devices 全清、scan 停轮询、dialog 取消待确认、
  //   notice 清旧提示（新提示在清理后设置，不会被误清）；
  // - 模块级 composable/视图本地状态：经 sessionReset 注册表统一
  //   reset（配置明文弹窗、WiFi 密码、短信表单+请求号、详情/
  //   收件箱/事件缓存、设置页密码、增强转发弹窗等，见各模块
  //   registerSessionReset）。未加载模块无状态、无需清理。
  // 单项失败不阻塞其余清理与登出主流程。
  function _clearSessionData() {
    try {
      useDevicesStore().reset()
    } catch {
      // store 未就绪时不阻塞登出主流程
    }
    try {
      useScanStore().reset()
    } catch { /* 同上 */ }
    try {
      useDialogStore().reset()
    } catch { /* 同上 */ }
    try {
      useNoticeStore().clear()
    } catch { /* 同上 */ }
    runSessionResets()
  }

  // 同步进入 guest：先置状态再清数据，任何并发 401/守卫看到的都是
  // 已失效状态，不会重复触发。返回是否发生了状态迁移。
  function _becomeGuest() {
    authSeq++
    restorePromise = null
    const wasGuest = status.value === 'guest'
    status.value = 'guest'
    username.value = ''
    uiPass.value = ''
    clearStoredAuth()
    _clearSessionData()
    return !wasGuest
  }

  // 401 拦截回调（client 已排除 login/logout/me/change-password）。
  // 已是 guest 时直接返回 false：不重复提示、不重复导航、不发请求。
  function handleUnauthorized() {
    if (status.value === 'guest' || endingSession) return false
    endingSession = true
    try {
      _becomeGuest()
      useNoticeStore().set('登录已失效，请重新登录', 'err')
      return true
    } finally {
      endingSession = false
    }
  }

  // 改密成功等「服务端已吊销会话」场景：本地同步失效 + 提示，
  // 导航由调用方负责。
  function expireSession(message) {
    _becomeGuest()
    if (message) useNoticeStore().set(message, 'info')
  }

  // F4/F5：username 透传（非凭据可 trim），password 原样不 trim，
  // 空判断用 === ''。失败保留输入（F7），不清空 uiPass。
  async function login(nextUsername, nextPassword) {
    const notice = useNoticeStore()
    const user = (nextUsername !== undefined ? String(nextUsername) : uiUser.value).trim()
    const password = nextPassword !== undefined ? String(nextPassword) : uiPass.value
    uiUser.value = user
    uiPass.value = password
    if (!user) {
      notice.set('请输入用户名', 'err')
      return false
    }
    if (password === '') {
      notice.set('请输入密码', 'err')
      return false
    }
    loading.value = true
    notice.clear()
    try {
      const data = ensureOk(await loginApi(user, password), '登录失败')
      authSeq++
      restorePromise = null
      // P1-14 双保险：进入新会话前再清一遍旧会话残留（正常路径
      // 已在 _becomeGuest 清过），重登不见上一账号明文/缓存。
      _clearSessionData()
      status.value = 'authed'
      username.value = (data && data.username) || user
      uiPass.value = ''
      notice.set('登录成功', 'ok')
      return true
    } catch (e) {
      authSeq++
      restorePromise = null
      status.value = 'guest'
      clearStoredAuth()
      const code = e && e.response && e.response.status
      if (code === 429) {
        notice.set(errText(e, '登录尝试过于频繁，请稍后再试'), 'err')
      } else if (code === 401) {
        notice.set(errText(e, '用户名或密码错误'), 'err')
      } else {
        notice.set(errText(e, '连接失败，请检查服务是否运行'), 'err')
      }
      return false
    } finally {
      loading.value = false
    }
  }

  async function logout(showMsg = false) {
    const notice = useNoticeStore()
    // F1：先同步置 guest + 清数据，再发 logout 请求；请求本身即使
    // 401 也被拦截器排除，不可能递归。
    _becomeGuest()
    try {
      await logoutApi()
    } catch {
      // 会话可能已过期，本地状态已清，忽略
    }
    if (showMsg) {
      notice.set('已退出登录', 'info')
    } else {
      notice.clear()
    }
  }

  // F6 单飞 restore。已 authed 直接 true、已 guest 直接 false
  // （force=true 时重新探活，供登录页「重新检测」）。
  // 网络错误：保持 unknown（原 authed 不降级），返回当前是否 authed，
  // 绝不 logout 销毁会话（删原版 health 失败即 logout）。
  function restore(force = false) {
    if (restorePromise) return restorePromise
    if (!force && status.value === 'authed') return Promise.resolve(true)
    if (!force && status.value === 'guest') return Promise.resolve(false)
    const seq = authSeq
    const p = (async () => {
      const r = await checkAuth()
      // 探活在途期间已发生登录/登出/失效等状态变更，丢弃陈旧结果不写状态
      if (seq !== authSeq) return status.value === 'authed'
      if (r.ok) {
        authSeq++
        status.value = 'authed'
        username.value = r.username || username.value
        if (r.username) uiUser.value = r.username
        return true
      }
      if (r.unauthorized) {
        _becomeGuest()
        return false
      }
      // 网络错误/5xx：状态未知，不销毁会话
      if (status.value !== 'authed') status.value = 'unknown'
      return status.value === 'authed'
    })().finally(() => {
      if (restorePromise === p) restorePromise = null
    })
    restorePromise = p
    return p
  }

  return {
    status,
    authed,
    username,
    loading,
    uiUser,
    uiPass,
    login,
    logout,
    restore,
    handleUnauthorized,
    expireSession
  }
})
