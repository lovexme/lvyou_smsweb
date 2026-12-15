import { registerSessionReset } from './sessionReset.js'

// 只读短信列表的业务字段。devId 是固件标识，不能当作设备表主键使用。
export function makeReplyDraft(tab, item) {
  if (!item || (tab !== 'inbox' && tab !== 'sent')) return null
  const incoming = tab === 'inbox'
  const raw = incoming ? item.peer : item.phone
  const phone = typeof raw === 'string' ? raw.trim() : ''
  // 与 useMessaging 的收件人格式一致，不猜测或改写号码。
  if (!/^\+?[0-9]{5,15}$/.test(phone)) return null
  const validSim = Number.isSafeInteger(item.device_id) && item.device_id > 0 &&
    (item.slot === 1 || item.slot === 2)
  return {
    kind: incoming ? 'reply' : 'edit',
    deviceId: validSim ? item.device_id : null,
    slot: validSim ? item.slot : null,
    phone,
    content: !incoming && typeof item.content === 'string' ? item.content : ''
  }
}

// 路由切换有 out-in 动画，router.push 成功时接收页面可能尚未挂载。
// 草稿只在内存中交接一次，超时、登出、取消跳转一律清除。
let pending = null
let expiry
function clearDraft() {
  clearTimeout(expiry)
  pending = null
}
registerSessionReset(clearDraft)

export function stageReplyDraft(draft) {
  clearDraft()
  if (!draft) return () => {}
  const entry = { ...draft }
  pending = entry
  const cancel = () => {
    if (pending === entry) clearDraft()
  }
  expiry = setTimeout(cancel, 30000)
  return cancel
}

export function takeReplyDraft() {
  const draft = pending
  clearDraft()
  return draft
}
