import { TOKEN_EXPIRES_KEY, TOKEN_KEY, api, unwrap } from './client'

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
    const data = unwrap(resp) || {}
    if (data.ok === false) return { ok: false, unauthorized: true }
    return {
      ok: true,
      username: data.username || '',
      expiresIn: data.expiresIn || 0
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

// 改密 API 统一在 api/endpoints.js changePasswordApi（集成去重）。
