// The UI only accepts literal private IPv4 targets. The server enforces scope
// independently. A /24 inferred from an address is a hint, not a netmask.
function ipv4(host) {
  const parts = host.split('.')
  if (parts.length !== 4 || parts.some(p => !/^(0|[1-9]\d{0,2})$/.test(p) || Number(p) > 255)) return null
  return parts.map(Number)
}

export function privateHint(host) {
  const parts = ipv4(String(host || ''))
  if (!parts) return ''
  const [a, b] = parts
  const local = a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168)
  return local ? parts.slice(0, 3).join('.') + '.0/24' : ''
}

// Mirror the server's CIDR, dotted-mask and bare-address formats. The largest
// permitted network (/22) always fits inside the matching RFC 1918 block.
export function parseTarget(value) {
  const text = typeof value === 'string' ? value.trim() : ''
  const [ip, suffix, extra] = text.split('/').map(s => s.trim())
  if (extra !== undefined || !privateHint(ip)) return null
  let prefix = 32
  if (suffix !== undefined) {
    if (/^\d{1,2}$/.test(suffix)) prefix = Number(suffix)
    else {
      const mask = ipv4(suffix)?.map(o => o.toString(2).padStart(8, '0')).join('')
      if (!mask || !/^1+0*$/.test(mask)) return null
      prefix = mask.lastIndexOf('1') + 1
    }
  }
  if (prefix < 22 || prefix > 32) return null
  if (prefix === 32) return { cidr: ip, single: true, total: 1 }
  const [a, b, c, d] = ipv4(ip)
  const size = 2 ** (32 - prefix)
  const base = Math.floor((c * 256 + d) / size) * size
  return {
    cidr: [a, b, Math.floor(base / 256), base % 256].join('.') + '/' + prefix,
    single: false,
    total: size === 2 ? 2 : size - 2
  }
}

export function scanHints(devices, hostname, choices = [], previous = '') {
  const rows = new Map()
  function add(value, source) {
    const cidr = parseTarget(value)?.cidr
    if (cidr && !rows.has(cidr)) rows.set(cidr, source)
  }
  add(previous, '上次扫描')
  for (const item of choices) add(item?.cidr, item?.source || '服务器')
  for (const device of devices) add(privateHint(device.ip), '已有设备')
  add(privateHint(hostname), '面板地址')
  return [...rows].map(([cidr, source]) => ({ cidr, source }))
}

export function canAutoSelect(network) {
  // Older servers only returned the configured networkMode.
  return network == null || !!parseTarget(network.automatic)
}

export function validateScan({ automatic, input, port, timeout, user, password }) {
  const target = automatic ? null : parseTarget(input)
  if (!automatic && !target) return '请填写私有 IPv4 地址或 /22 至 /32 的内网网段。'
  if (!Number.isInteger(port) || port < 1 || port > 65535) return '设备端口应为 1 到 65535 的整数。'
  if (!Number.isInteger(timeout) || timeout < 50 || timeout > 2000) return '连接超时应为 50 到 2000 毫秒的整数。'
  if (user || password) {
    if (!target?.single) return '只能为单台设备指定账号和密码。'
    if (!user.trim() || !password.trim()) return '请同时填写设备账号和密码，或全部留空使用默认值。'
  }
  return ''
}

export function scanPayload(options, network = null) {
  if (validateScan(options)) return null
  const { automatic, input, port, timeout, user, password } = options
  const payload = { port, timeout_ms: timeout }
  if (!automatic) payload.cidr = parseTarget(input).cidr
  // Pin the displayed scope even if the default route changes while the dialog is open.
  else if (network != null) {
    const shown = parseTarget(network.automatic)
    if (!shown) return null
    payload.cidr = shown.cidr
  }
  if (user && password) Object.assign(payload, { user: user.trim(), password })
  return payload
}

export function scanSummary(st) {
  if (!st) return ''
  const probed = st.probed ?? st.scanned ?? 0
  const total = st.total ?? st.total_ips ?? 0
  const result = [`已探测 ${probed}/${total}`, `发现 ${st.found || 0} 台`]
  if (st.save_failed) result.push(`入库失败 ${st.save_failed} 台`)
  if (st.failed) result.push(`未发现板子的地址 ${st.failed} 个`)
  return result.join('，')
}

export function scanReasons(status) {
  const reasons = status?.failure_reasons
  if (!reasons) return ''
  const labels = { auth_failed: '认证失败', timeout: '超时', unreachable: '无法连接', unrecognized: '未识别为板子', other: '其他' }
  return Object.entries(labels)
    .filter(([key]) => Number.isSafeInteger(reasons[key]) && reasons[key] > 0)
    .map(([key, label]) => label + ' ' + reasons[key])
    .join('，')
}

// Keep only an acknowledged IPv4 range for this tab. Do not serialize the
// form, the request, device credentials or deployment diagnostics.
const LAST_RANGE = 'lvyou.scan.range'
export function previousRange() {
  try {
    return parseTarget(sessionStorage.getItem(LAST_RANGE))?.cidr || ''
  } catch {
    return ''
  }
}

export function rememberRange(value) {
  try {
    if (value === null) sessionStorage.removeItem(LAST_RANGE)
    else {
      const range = parseTarget(value)
      if (range) sessionStorage.setItem(LAST_RANGE, range.cidr)
    }
  } catch {
    // Storage may be unavailable in private browsing.
  }
}
