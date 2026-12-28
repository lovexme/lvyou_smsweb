// 新短信通知（5.9.10）：未读数增加时弹浏览器通知，开关存浏览器本地。
const KEY = 'lvyou.newSmsNotify'

export function loadSmsNotifyEnabled() {
  try {
    return localStorage.getItem(KEY) === '1'
  } catch {
    return false
  }
}

export function saveSmsNotifyEnabled(on) {
  try {
    if (on) localStorage.setItem(KEY, '1')
    else localStorage.removeItem(KEY)
  } catch {
    /* 隐私模式忽略 */
  }
}

// 首次拿到基线不提示；只有未读数增加才算新短信。
export function newSmsDelta(previous, next) {
  if (!Number.isFinite(next) || next <= 0) return 0
  if (previous === null || previous === undefined || !Number.isFinite(previous)) return 0
  return next > previous ? next - previous : 0
}

export function smsNotifyBody(delta, total) {
  return `收到 ${delta} 条新短信，收件箱共 ${total} 条未读`
}

let lastUnread = null
export function resetSmsNotifyBaseline() {
  lastUnread = null
}

// 返回新短信增量（0 表示无新短信），并推进基线。
export function trackUnread(next) {
  const delta = newSmsDelta(lastUnread, next)
  if (Number.isFinite(next)) lastUnread = next
  return delta
}

export function showSmsNotification(delta, total) {
  if (typeof Notification === 'undefined') return false
  if (Notification.permission !== 'granted') return false
  try {
    new Notification('新短信', { body: smsNotifyBody(delta, total), tag: 'lvyou-new-sms' })
    return true
  } catch {
    return false
  }
}
