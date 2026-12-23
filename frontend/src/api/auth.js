import { TOKEN_EXPIRES_KEY, TOKEN_KEY, api, unwrap, requireOk } from './client'

// token 在 httpOnly cookie，JS 不接触。本模块负责：
// (a) 探 GET /api/me 判会话（区分 401 与网络错误，F6）；
// (b) 清旧版 storage 残留。改密 API 在 endpoints.js。
const _LEGACY_KEYS = [TOKEN_KEY, TOKEN_EXPIRES_KEY]

function _purgeLegacyStorage() {
  try {
    for (const k of _LEGACY_KEYS) {
      window.sessionStorage.removeItem(k)
      window.localStorage.removeItem(k)
    }
  } catch {
    // 私密模式等 storage 不可用时静默，不阻塞登录页。
  }
}

// 返回三态探活结果：
//   { ok:true, username, expiresIn }      会话有效
//   { ok:false, unauthorized:true }       401，会话确实失效
//   { ok:false, unauthorized:false }      网络错误/5xx，状态未知，
//                                          调用方不得销毁会话（F6）
export async function checkAuth() {
  _purgeLegacyStorage()
  try {
    const resp = await api.get('/api/me')
    const data = requireOk(unwrap(resp), '无法确认会话状态')
    if (typeof data.username !== 'string' || !data.username
        || !Number.isFinite(data.expiresIn) || data.expiresIn < 0) {
      throw new Error('无法确认会话状态')
    }
    return {
      ok: true,
      username: data.username || '',
      expiresIn: data.expiresIn,
      csrfCookieName: data.csrf_cookie_name
    }
  } catch (e) {
    const status = e && e.response && e.response.status
    return { ok: false, unauthorized: status === 401, error: e }
  }
}

export function saveAuth() {
  _purgeLegacyStorage()
}

export function clearStoredAuth() {
  _purgeLegacyStorage()
}

export async function restoreAuth() {
  const r = await checkAuth()
  return r.ok
}

// An interrupted logout must not silently resume a still valid HttpOnly cookie
// on reload. Persist only the intent, never credentials or token/CSRF values.
const LOGOUT_PENDING_KEY = 'board_mgr_logout_pending'
let pendingInMemory = null

export function hasPendingLogout() {
  if (pendingInMemory) return true
  let accessible = false
  for (const storage of ['localStorage', 'sessionStorage']) {
    try {
      const marker = window[storage].getItem(LOGOUT_PENDING_KEY)
      accessible = true
      if (marker === '1') return true
    } catch { /* storage blocked: try the other store */ }
  }
  // No readable storage at startup means prior logout intent cannot be
  // confirmed. Require explicit login rather than silently resuming a cookie.
  return !accessible && pendingInMemory !== false
}

export function setPendingLogout(pending) {
  pendingInMemory = pending
  for (const storage of ['localStorage', 'sessionStorage']) {
    try {
      if (pending) {
        window[storage].setItem(LOGOUT_PENDING_KEY, '1')
      } else {
        window[storage].removeItem(LOGOUT_PENDING_KEY)
      }
    } catch { /* best effort when storage is denied */ }
  }
}

// 改密 API 统一在 api/endpoints.js changePasswordApi（集成去重）。
