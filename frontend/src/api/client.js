import { trackBatches } from '../stores/tasks.js'
import axios from 'axios'

// withCredentials: 浏览器携带 httpOnly 会话 cookie（同源亦然）。
// timeout 30s（原版无超时，请求可无限挂；frontend-deploy §2.4），
// 长请求（批量/扫描）由 endpoints 按端点放宽覆盖。
export const api = axios.create({ baseURL: '', withCredentials: true, timeout: 30000 })

// 兼容垫片常量：仅供 api/auth.js 清理旧版浏览器残留 key。
export const TOKEN_KEY = 'board_mgr_token'
export const TOKEN_EXPIRES_KEY = 'board_mgr_token_expires'
export const CSRF_COOKIE_NAME = 'board_mgr_csrf'
export const CSRF_HEADER_NAME = 'X-CSRF-Token'
let csrfCookieName = CSRF_COOKIE_NAME
let sessionGeneration = 0

export function setCsrfCookieName(name) {
  // Legacy servers omit the advertised name. Only valid cookie names are accepted.
  csrfCookieName = typeof name === 'string' && /^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(name)
    ? name : CSRF_COOKIE_NAME
}

export function advanceSessionGeneration() {
  return ++sessionGeneration
}

export function currentSessionGeneration() {
  return sessionGeneration
}

export function setToken(_token) {
  // No-op：token 在 httpOnly cookie，JS 不接触。
}

export function clearToken() {
  // No-op：登出由服务端清 cookie。
}

function _readCookie(name) {
  const escaped = name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const m = document.cookie.match(new RegExp('(?:^|; )' + escaped + '=([^;]*)'))
  if (!m) return ''
  try {
    return decodeURIComponent(m[1])
  } catch {
    // cookie 值含非法 % 序列时不得抛 URIError 阻断全部写请求，回退原始值
    return m[1]
  }
}

const _CSRF_SAFE_METHODS = new Set(['GET', 'HEAD', 'OPTIONS'])

api.interceptors.request.use((config) => {
  config.sessionGeneration = sessionGeneration
  const method = (config.method || 'get').toUpperCase()
  if (_CSRF_SAFE_METHODS.has(method)) return config
  const csrf = _readCookie(csrfCookieName)
  if (csrf) {
    config.headers = config.headers || {}
    config.headers[CSRF_HEADER_NAME] = csrf
  }
  return config
}, error => { throw error }, { synchronous: true })

// ---- F1：401 拦截不递归 ----
// 排除端点：login（密码错 401）、logout（过期登出 401）、me（探活 401
// 由 restore 处理）、change-password（当前口令错 401，不是会话失效）。
// 拦截器本身不发任何请求、不 await，只同步回调 handler（main.js 注册
// auth.handleUnauthorized：先同步置 guest + 清数据 + 跳登录），因此
// 不存在原版「401 -> logout() -> logout 又 401 -> 无限刷」的递归。
const _UNAUTHORIZED_EXEMPT = new Set([
  '/api/login',
  '/api/logout',
  '/api/me',
  '/api/change-password'
])

let _unauthorizedHandler = null

export function setUnauthorizedHandler(handler) {
  _unauthorizedHandler = typeof handler === 'function' ? handler : null
}

function _requestPath(error) {
  const url = error && error.config && error.config.url
  if (!url) return ''
  try {
    return new URL(url, 'http://localhost').pathname
  } catch {
    return String(url).split('?')[0]
  }
}

api.interceptors.response.use(
  response => response,
  error => {
    const status = error && error.response && error.response.status
    if (status === 401 && error.config?.sessionGeneration === sessionGeneration
      && _unauthorizedHandler && !_UNAUTHORIZED_EXEMPT.has(_requestPath(error))) {
      try {
        _unauthorizedHandler(error)
      } catch {
        // handler 异常不得吞掉原始错误
      }
    }
    return Promise.reject(error)
  }
)

// ---- 错误归一化 ----
// detail 可能是字符串、422 数组 [{msg,...}] 或对象；不把 JSON 数组
// 直接弹给用户（frontend-deploy §2.4）。
function responseMessage(data) {
  const detail = data?.detail
  const parts = Array.isArray(detail) ? detail : [detail]
  const messages = parts.map(part => {
    if (typeof part === 'string') return part
    return [part?.msg, part?.message, part?.detail].find(value => typeof value === 'string' && value.trim())
  }).filter(value => value?.trim())
  if (messages.length) return messages.join('；')
  return [data?.message, data?.error].find(value => typeof value === 'string' && value.trim())
}

export function errText(e, fallback) {
  const message = responseMessage(e?.response?.data ?? e?.data)
  if (message) return message
  const status = e?.response?.status
  if (status === 429) return '操作过于频繁，请稍后再试'
  if (status) return (fallback || '请求失败') + '（HTTP ' + status + '）'
  if (e?.code === 'ECONNABORTED' || e?.code === 'ETIMEDOUT' || /timeout/i.test(e?.message || '')) {
    return '请求超时，结果未确认，请刷新核对后再决定是否重试'
  }
  if (e?.code === 'ERR_NETWORK' || /network error/i.test(e?.message || '')) {
    return '网络连接失败，请检查服务是否在线'
  }
  return fallback || e?.message || '网络连接失败，请检查服务是否在线'
}

// F7 双保险：HTTP 200 但 ok:false 按失败处理（抛带 detail 的 Error，
// 调用方 catch 后保留输入、不报成功）。
export function ensureOk(data, fallback) {
  if (data && data.ok === false) {
    const err = new Error(responseMessage(data) || fallback || '操作失败')
    err.data = data
    throw err
  }
  return data
}

// Auth responses must explicitly confirm success; HTTP 200 alone may be a
// reverse proxy fallback HTML page, malformed JSON or an unrelated payload.
export function requireOk(data, fallback = '未能确认操作成功') {
  ensureOk(data, fallback)
  if (!data || typeof data !== 'object' || Array.isArray(data) || data.ok !== true) {
    throw new Error(fallback)
  }
  return data
}

// endpoints 既有函数多返回 axios response，个别返回 data；统一解包。
export function unwrap(resp) {
  return resp && typeof resp === 'object' && 'data' in resp && 'status' in resp
    ? resp.data
    : resp
}

trackBatches(api)
