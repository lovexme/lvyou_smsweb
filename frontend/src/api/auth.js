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
      csrfCookieName: data.csrf_cookie_name,
      sessionGeneration: validSessionGeneration(data.session_generation) ? data.session_generation : null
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

// The value is a non-authorizing server-generated identifier, not the actual
// token or CSRF cookie. An old "1" marker has no bound session and must never
// be used to retry a logout against whichever session is now in the browser.
export const LOGOUT_PENDING_KEY = 'board_mgr_logout_pending'
export function validSessionGeneration(value) {
  return typeof value === 'string' && /^[a-f0-9]{64}$/.test(value)
}
// undefined: storage unavailable at startup; null: no pending logout;
// "1": legacy/unbound intent; hex identifier: known session to revoke.
let memoryMarker
let writeOverride = false
let lastReadable
let localWritable
function readStorage() {
  for (const name of ['localStorage', 'sessionStorage']) {
    try {
      const storage = window[name]
      const value = storage.getItem(LOGOUT_PENDING_KEY)
      // Some privacy modes allow reads but deny writes. Probe a dedicated
      // non-auth key once so a writable per-tab fallback is not ignored.
      if (name === 'localStorage' && value === null) {
        if (localWritable === undefined) {
          const probeKey = 'board_mgr_logout_storage_probe'
          try {
            const old = storage.getItem(probeKey)
            storage.setItem(probeKey, '1')
            if (old === null) storage.removeItem(probeKey)
            else storage.setItem(probeKey, old)
            localWritable = true
          } catch { localWritable = false }
        }
        if (!localWritable) continue
      }
      return { name, storage, value: value === null ? null : validSessionGeneration(value) ? value : '1' }
    } catch { /* fall back only when shared storage is unavailable */ }
  }
  return null
}

export function pendingLogoutMarker() {
  const read = readStorage()
  if (!read) return memoryMarker
  // A successful shared storage read is authoritative. Only retain a local
  // override if this tab's write failed and nobody has changed that value.
  if (writeOverride && read.value === lastReadable) return memoryMarker
  writeOverride = false
  memoryMarker = read.value
  return memoryMarker
}

export function hasPendingLogout() {
  return pendingLogoutMarker() !== null
}

export function setPendingLogout(pending, generation) {
  const marker = pending ? (validSessionGeneration(generation) ? generation : '1') : null
  const read = readStorage()
  memoryMarker = marker
  writeOverride = false
  if (!read) return
  try {
    if (marker === null) read.storage.removeItem(LOGOUT_PENDING_KEY)
    else read.storage.setItem(LOGOUT_PENDING_KEY, marker)
  } catch {
    // Storage may be readable but write denied. Preserve intent in memory,
    // and try the per-tab fallback if shared storage became unwritable.
    if (read.name === 'localStorage') {
      localWritable = false
      try {
        if (marker === null) window.sessionStorage.removeItem(LOGOUT_PENDING_KEY)
        else window.sessionStorage.setItem(LOGOUT_PENDING_KEY, marker)
      } catch { /* memory is the remaining fallback */ }
    }
    writeOverride = true
    lastReadable = read.value
    return
  }
  if (read.name === 'localStorage') {
    // Remove old per-tab shadow values: shared localStorage is authoritative.
    try { window.sessionStorage.removeItem(LOGOUT_PENDING_KEY) } catch { /* optional fallback */ }
  }
}

// 改密 API 统一在 api/endpoints.js changePasswordApi（集成去重）。
