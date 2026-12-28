// 号码备注只保存在当前浏览器，按设备身份与 SIM 槽位区分，不改后端数据契约。
const KEY = 'lvyou.numberRemarks'
const MAX_LENGTH = 80

function identityOf(number) {
  const deviceId = String(number?.deviceId ?? '')
  const instanceId = String(number?.instance_id ?? '')
  const slot = String(number?.slot ?? '')
  if (!deviceId || !slot) return ''
  return `${instanceId}|${deviceId}|${slot}`
}

export function loadNumberRemarks() {
  try {
    const value = JSON.parse(localStorage.getItem(KEY) || '{}')
    if (!value || typeof value !== 'object' || Array.isArray(value)) return {}
    return Object.fromEntries(Object.entries(value).filter(([, text]) => typeof text === 'string'))
  } catch { return {} }
}

export function numberRemark(number, remarks = loadNumberRemarks()) {
  const key = identityOf(number)
  return key ? String(remarks[key] || '') : ''
}

export function setNumberRemark(remarks, number, value) {
  const key = identityOf(number)
  if (!key) return { ...remarks }
  const text = String(value ?? '').trim().slice(0, MAX_LENGTH)
  const next = { ...remarks }
  if (text) next[key] = text
  else delete next[key]
  try { localStorage.setItem(KEY, JSON.stringify(next)) } catch { /* 隐私模式忽略 */ }
  return next
}

export const numberRemarkMaxLength = MAX_LENGTH
