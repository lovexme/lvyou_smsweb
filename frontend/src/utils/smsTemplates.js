export const TEMPLATE_LIMIT = 20
export const SMS_LIMIT = 500
export const textLength = text => Array.from(text).length

function storageKey(user) {
  if (typeof user !== 'string' || !user.trim()) throw new Error('请先登录再管理模板')
  return 'lvyou.smsTemplates.v1:' + user
}

function validate(items) {
  if (!Array.isArray(items) || items.length > TEMPLATE_LIMIT) {
    throw new Error('最多保存 ' + TEMPLATE_LIMIT + ' 个模板')
  }
  const names = new Set()
  return items.map(item => {
    const name = typeof item?.name === 'string' ? item.name.trim() : ''
    const body = typeof item?.body === 'string' ? item.body : ''
    if (!name || textLength(name) > 24) throw new Error('模板名称需要 1 至 24 个字')
    if (names.has(name)) throw new Error('名称已使用，请换一个名称')
    if (!body.trim() || textLength(body) > SMS_LIMIT) throw new Error('模板正文需要 1 至 500 个字')
    names.add(name)
    // 只允许存储明确编辑的名称和正文。
    return { name, body }
  })
}

export function readTemplates(storage, user) {
  const raw = storage.getItem(storageKey(user))
  return raw === null ? [] : validate(JSON.parse(raw))
}

export function writeTemplates(storage, user, previous, next) {
  const clean = validate(next)
  const current = readTemplates(storage, user)
  if (JSON.stringify(current) !== JSON.stringify(previous)) {
    throw new Error('模板已在其他页面修改，请关闭模板面板后重新打开')
  }
  if (clean.length) storage.setItem(storageKey(user), JSON.stringify(clean))
  else storage.removeItem(storageKey(user))
  return clean
}

export function appendTemplate(content, body) {
  const text = content + body
  if (textLength(text) > SMS_LIMIT) throw new Error('追加后将超过 500 字，请先缩短短信或模板')
  return text
}
