// 常用短信模板：只保存在浏览器本地（lvyou.smsTemplates），最多 20 条，
// 按内容去重；不改后端接口、不跨浏览器同步。
const KEY = 'lvyou.smsTemplates'
const MAX = 20

export function loadTemplates() {
  try {
    const raw = JSON.parse(localStorage.getItem(KEY) || '[]')
    if (!Array.isArray(raw)) return []
    return raw.filter(t => t && typeof t.text === 'string' && t.text.trim())
  } catch { return [] }
}

export function saveTemplates(list) {
  try { localStorage.setItem(KEY, JSON.stringify(list)) } catch { /* 隐私模式忽略 */ }
}

// 同内容视为同一条模板：刷新名称并挪到最前；否则新增。
export function addTemplate(list, text) {
  const body = String(text ?? '').trim()
  if (!body) return list
  const name = body.replace(/\s+/g, ' ').slice(0, 12)
  const rest = list.filter(t => t.text !== body)
  return [{ id: Date.now().toString(36) + Math.random().toString(36).slice(2, 6), name, text: body }, ...rest].slice(0, MAX)
}

export function removeTemplate(list, id) {
  return list.filter(t => t.id !== id)
}
