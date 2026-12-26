// Match src/config.rs is_placeholder_secret without modifying the submitted value.
const templatePasswords = new Set([
  'changemestrongpassword', 'changemepassword', 'changeme', 'replaceme',
  'replacewithstrongpassword', 'yourpassword', 'yourstrongpassword',
  'strongpassword', 'placeholder', 'placeholderpassword'
])

function isTemplatePassword(password) {
  const value = password.trim()
  return (value.startsWith('<') && value.endsWith('>') && value.length > 2) ||
    (value.startsWith('{{') && value.endsWith('}}')) ||
    (value.startsWith('${') && value.endsWith('}')) ||
    templatePasswords.has(value.replace(/[^a-z0-9]/gi, '').toLowerCase())
}

export function confirmationError(password, confirmation) {
  if (!confirmation) return '请再次输入密码'
  return password === confirmation ? '' : '两次输入的密码不一致'
}

// 与后端 chars().count() 保持一致。只检查空白，不改写用户的密码。
export function passwordFeedback(password) {
  const length = Array.from(password).length
  const mixed = [/[a-z]/, /[A-Z]/, /[0-9]/, /[^a-zA-Z0-9\s]/].filter(r => r.test(password)).length
  const error = !password.trim() ? '请输入非空白密码'
    : length < 8 ? '密码至少需要 8 个字符'
    : isTemplatePassword(password) ? '不能使用默认密码或模板中的占位密码' : ''
  let strength = 0
  if (length) {
    if (error || new Set(password).size < 4) strength = 1
    else if (length >= 12 && (mixed >= 3 || length >= 16)) strength = 4
    else strength = mixed >= 2 || length >= 12 ? 3 : 2
  }
  return { length, error, strength, label: ['待输入', '弱', '一般', '良好', '强'][strength] }
}

// 只生成 NAS 面板配置提示，网页无法为 Docker 重建端口映射。
export function portExample(deployment, raw) {
  const value = String(raw || '').trim()
  if (!/^\d{1,5}$/.test(value) || +value < 1 || +value > 65535) return null
  const inferred = { likely_host: 'host', likely_bridge: 'bridge' }[deployment.network?.mode]
  const declared = deployment.networkMode
  const mode = !deployment.container ? 'native'
    : inferred && declared && inferred !== declared ? null : inferred || declared
  const settings = []
  if (mode !== 'bridge') settings.push({ title: mode === 'native' ? '本机环境变量' : 'Host 环境变量', value: 'SERVER_PORT=' + Number(value) })
  if (deployment.container && mode !== 'host') settings.push({ title: 'Bridge 端口映射（宿主机 → 容器）', value: Number(value) + ':' + deployment.port })
  return settings
}


// Legacy servers omit code_required and still require a code.
export function setupRequiresCode(status) { return status?.code_required !== false }

// Display-only classification. Older servers have no mode; keep the original
// code_required handling and do not infer policy from a missing field.
export function setupModeLabel(mode) {
  if (mode === 'open') return '开放首设'
  if (mode === 'lan') return '内网保护首设'
  if (mode === 'code') return '设置码保护首设'
  return ''
}

export function setupPayload(code, password) {
  return {
    ...(typeof code === 'string' && code.length ? { code } : {}),
    ...(password === undefined ? {} : { password })
  }
}
