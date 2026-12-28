// 空卡槽告警忽略（5.9.10）：只忽略「仅未检测到卡」这类告警，持久化在浏览器本地。
const KEY = 'lvyou.ignoredEmptySlotAlerts'

export function loadIgnoredEmptySlots() {
  try {
    const data = JSON.parse(localStorage.getItem(KEY) || '{}')
    return data && typeof data === 'object' && !Array.isArray(data) ? data : {}
  } catch {
    return {}
  }
}

export function saveIgnoredEmptySlots(map) {
  try {
    localStorage.setItem(KEY, JSON.stringify(map || {}))
  } catch {
    /* 隐私模式忽略 */
  }
}

// 仅空卡槽告警（未检测到卡）可忽略；离线/信号弱/未注册等其他告警不受影响。
export function emptySlotOnly(issues) {
  return Array.isArray(issues) && issues.length > 0 &&
    issues.every(issue => /未检测到卡/.test(String(issue)))
}

export function alertKey(alert) {
  return `${alert && alert.id}|${(alert && Array.isArray(alert.issues) ? alert.issues : []).join(',')}`
}

export function ignoreAlert(map, alert) {
  const next = { ...(map || {}) }
  next[alertKey(alert)] = Date.now()
  return next
}

export function restoreAlert(map, alert) {
  const next = { ...(map || {}) }
  delete next[alertKey(alert)]
  return next
}

export function isIgnored(map, alert) {
  return Object.hasOwn(map || {}, alertKey(alert))
}
