// 配置模板（5.9.10）：保存正则替换规则（pattern/replacement/flags），浏览器本地存储。
const KEY = 'lvyou.configTemplates'
const MAX = 20

export function loadConfigTemplates() {
  try {
    const data = JSON.parse(localStorage.getItem(KEY) || '[]')
    return Array.isArray(data)
      ? data.filter(t => t && typeof t.name === 'string' && typeof t.pattern === 'string')
      : []
  } catch {
    return []
  }
}

export function saveConfigTemplates(list) {
  try {
    localStorage.setItem(KEY, JSON.stringify(list || []))
  } catch {
    /* 隐私模式忽略 */
  }
}

export function addConfigTemplate(list, tpl) {
  const name = String((tpl && tpl.name) || '').trim()
  if (!name) return [...(list || [])]
  const entry = {
    name,
    pattern: String(tpl.pattern || ''),
    replacement: String(tpl.replacement || ''),
    flags: String(tpl.flags || '')
  }
  const rest = (list || []).filter(t => t.name !== name)
  return [entry, ...rest].slice(0, MAX)
}

export function removeConfigTemplate(list, name) {
  return (list || []).filter(t => t.name !== name)
}
