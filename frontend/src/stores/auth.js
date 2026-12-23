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

import { errText, requireOk, unwrap, advanceSessionGeneration, setCsrfCookieName } from '../api/client'
import { checkAuth, clearStoredAuth, hasPendingLogout, setPendingLogout } from '../api/auth'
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
  const logoutPending = ref(hasPendingLogout())
  const loading = ref(false)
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
    advanceSessionGeneration()
    restorePromise = null
    const wasGuest = status.value === 'guest'
    status.value = 'guest'
    username.value = ''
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

  // 单管理员模式：只提交密码，服务端确定内部审计身份。
  // 密码不 trim，不在 store 中保存明文。
  async function login(nextPassword) {
    const notice = useNoticeStore()
    const password = nextPassword === undefined ? '' : String(nextPassword)
    if (password === '') {
      notice.set('请输入密码', 'err')
      return false
    }
    if (endingSession || loading.value) return false
    // Invalidate old requests at login start, not just at login completion.
    const seq = ++authSeq
    advanceSessionGeneration()
    restorePromise = null
    loading.value = true
    notice.clear()
    try {
      requireOk(await loginApi(password), '登录结果未确认')
      if (seq !== authSeq) return false
      // Confirm the browser actually received a usable session cookie.
      const result = await checkAuth()
      if (seq !== authSeq) return false
      if (!result.ok) throw new Error('登录会话未确认，请检查浏览器 Cookie 和代理配置')
      authSeq++
      advanceSessionGeneration()
      restorePromise = null
      _clearSessionData()
      setCsrfCookieName(result.csrfCookieName)
      status.value = 'authed'
      username.value = result.username
      setPendingLogout(false)
      logoutPending.value = false
      notice.set('登录成功', 'ok')
      return true
    } catch (e) {
      if (seq !== authSeq) return false
      _becomeGuest()
      const code = e && e.response && e.response.status
      if (code === 429) {
        notice.set(errText(e, '登录尝试过于频繁，请稍后再试'), 'err')
      } else if (code === 401) {
        notice.set(errText(e, '密码错误'), 'err')
      } else {
        notice.set(errText(e, '登录会话未确认，请检查服务及浏览器 Cookie'), 'err')
      }
      return false
    } finally {
      loading.value = false
    }
  }

  async function logout(showMsg = false, retry = false) {
    if (endingSession || loading.value) return false
    const notice = useNoticeStore()
    // Persist before the request; a tab closed mid-request is unconfirmed too.
    setPendingLogout(true)
    logoutPending.value = true
    endingSession = true
    _becomeGuest()
    // Keep csrfCookieName untouched until logout uses it.
    try {
      if (retry) {
        // Reload lost the negotiated cookie name. Probe without restoring UI
        // state, then use the currently authenticated session just to revoke it.
        const result = await checkAuth()
        if (result.ok) setCsrfCookieName(result.csrfCookieName)
        else if (!result.unauthorized) throw new Error('退出结果未确认')
      }
      requireOk(unwrap(await logoutApi()), '退出结果未确认')
      setPendingLogout(false)
      logoutPending.value = false
      if (showMsg) notice.set('已退出登录', 'info')
      else notice.clear()
      return true
    } catch {
      notice.set('已退出本地界面，但服务器会话未确认注销，请重试注销。', 'warn')
      return false
    } finally {
      endingSession = false
    }
  }

  // F6 单飞 restore。已 authed 直接 true、已 guest 直接 false
  // （force=true 时重新探活，供登录页「重新检测」）。
  // 网络错误：保持 unknown（原 authed 不降级），返回当前是否 authed，
  // 绝不 logout 销毁会话（删原版 health 失败即 logout）。
  function restore(force = false) {
    if (endingSession || loading.value) return Promise.resolve(false)
    if (hasPendingLogout()) {
      logoutPending.value = true
      if (status.value !== 'guest') _becomeGuest()
      return Promise.resolve(false)
    }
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
        if (status.value !== 'authed') advanceSessionGeneration()
        setCsrfCookieName(r.csrfCookieName)
        status.value = 'authed'
        username.value = r.username || username.value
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
    logoutPending,
    login,
    logout,
    restore,
    handleUnauthorized,
    expireSession
  }
})
