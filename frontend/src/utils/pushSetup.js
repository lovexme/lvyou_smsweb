// 推送接入向导纯函数（D 路 v1.2）：URL 拼接、host/port 校验、
// 状态文案。无 DOM / 无存储依赖，可用 node --test 直接测。
// 安全口径：本模块永不接触真实 secret；路径 secret 只拼占位符
// `<密钥>`，不落 localStorage、不进日志。

export const DEFAULT_PUSH_ENDPOINT = '/api/push/device'
export const SECRET_PLACEHOLDER = '<密钥>'

const PLACEHOLDER_RE = /\{secret\}|<secret>|\$\{secret\}|:secret\b|SECRET/g

// 用户可能粘贴整段 URL（http://192.168.1.10:8000/api/...）：
// 只取 host[:port] 部分，其余丢弃，避免拼出双重 scheme/path。
export function normalizeHostInput(raw) {
  let s = String(raw ?? '').trim()
  if (!s) return { ok: false, host: '', port: null, error: '请填写服务器 IP 或域名' }
  s = s.replace(/^[a-z][a-z0-9+.-]*:\/\//i, '')
  // 去掉 userinfo
  const at = s.lastIndexOf('@')
  if (at >= 0) s = s.slice(at + 1)
  // 去掉 path/query/fragment
  s = s.split(/[/?#]/)[0].trim()
  if (!s) return { ok: false, host: '', port: null, error: '请填写服务器 IP 或域名' }
  if (/\s/.test(s)) return { ok: false, host: '', port: null, error: '地址不能包含空格' }

  let host = s
  let port = null
  if (s.startsWith('[')) {
    // IPv6 字面量 [::1] 或 [::1]:8000
    const close = s.indexOf(']')
    if (close < 0) return { ok: false, host: '', port: null, error: 'IPv6 地址缺少 ]' }
    host = s.slice(1, close)
    const rest = s.slice(close + 1)
    if (rest) {
      if (!/^:\d+$/.test(rest)) return { ok: false, host: '', port: null, error: '端口格式不正确' }
      port = Number(rest.slice(1))
    }
    if (!/^[0-9a-fA-F:]+$/.test(host) || !host.includes(':')) {
      return { ok: false, host: '', port: null, error: 'IPv6 地址格式不正确' }
    }
    return { ok: true, host: host.toLowerCase(), port, error: '' }
  }

  const colonCount = (s.match(/:/g) || []).length
  if (colonCount === 1) {
    const [h, p] = s.split(':')
    if (!/^\d+$/.test(p)) return { ok: false, host: '', port: null, error: '端口必须是数字' }
    host = h
    port = Number(p)
  } else if (colonCount > 1) {
    // 裸 IPv6（无括号）：按 host 处理，拼接时自动加括号
    if (!/^[0-9a-fA-F:]+$/.test(s)) return { ok: false, host: '', port: null, error: '地址格式不正确' }
    return { ok: true, host: s.toLowerCase(), port: null, error: '' }
  }

  host = host.replace(/\.$/, '').toLowerCase()
  if (!host) return { ok: false, host: '', port: null, error: '请填写服务器 IP 或域名' }
  if (/^\d+\.\d+\.\d+\.\d+$/.test(host)) {
    if (host.split('.').some(n => Number(n) > 255)) {
      return { ok: false, host: '', port: null, error: 'IP 地址每段应在 0-255' }
    }
  } else if (!/^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)*$/.test(host)) {
    return { ok: false, host: '', port: null, error: '域名格式不正确（只填 IP/域名，不要带路径）' }
  }
  return { ok: true, host, port, error: '' }
}

export function normalizePort(raw) {
  if (raw === '' || raw === null || raw === undefined) {
    return { ok: false, port: null, error: '请填写端口' }
  }
  const n = Number(raw)
  if (!Number.isInteger(n) || n < 1 || n > 65535) {
    return { ok: false, port: null, error: '端口应在 1-65535' }
  }
  return { ok: true, port: n, error: '' }
}

function hostForUrl(host) {
  return host.includes(':') ? `[${host}]` : host
}

function cleanPath(path, fallback) {
  const p = String(path ?? '').trim()
  if (!p) return fallback
  return p.startsWith('/') ? p : `/${p}`
}

// 设备上报地址（密钥头方式）：http://host:port<endpoint>
// endpoint 优先用服务端 status.endpoint，缺省 /api/push/device。
export function buildDevicePushUrl({ host, port, endpoint } = {}) {
  const h = normalizeHostInput(host)
  if (!h.ok) return { ok: false, url: '', error: h.error }
  const p = normalizePort(port ?? h.port)
  if (!p.ok) return { ok: false, url: '', error: p.error }
  const path = cleanPath(endpoint, DEFAULT_PUSH_ENDPOINT)
  return { ok: true, url: `http://${hostForUrl(h.host)}:${p.port}${path}`, error: '' }
}

// 路径 secret 方式：把模板里的 secret 占位符换成 <密钥> 展示占位，
// 绝不填真实值。模板缺省时按 <endpoint>/<密钥> 展示（仅指引形态，
// 以服务端 path_endpoint_template 为准）。
export function buildPathSecretUrl({ host, port, endpoint, pathTemplate } = {}) {
  const h = normalizeHostInput(host)
  if (!h.ok) return { ok: false, url: '', error: h.error }
  const p = normalizePort(port ?? h.port)
  if (!p.ok) return { ok: false, url: '', error: p.error }
  let path = cleanPath(pathTemplate, '')
  if (!path) path = `${cleanPath(endpoint, DEFAULT_PUSH_ENDPOINT)}/${SECRET_PLACEHOLDER}`
  else path = path.replace(PLACEHOLDER_RE, SECRET_PLACEHOLDER)
  return { ok: true, url: `http://${hostForUrl(h.host)}:${p.port}${path}`, error: '' }
}

// 是否像内网地址：推送接收端只许内网部署（roadmap §3），
// 公网 host 要在向导里明确警告。单标签主机名/*.local/*.lan 视为内网。
export function isLikelyPrivateHost(raw) {
  const h = normalizeHostInput(raw)
  if (!h.ok) return false
  const host = h.host
  if (host === 'localhost' || host === '::1') return true
  if (host.includes(':')) {
    return /^(fc|fd|fe8|fe9|fea|feb)/.test(host)
  }
  if (/^\d+\.\d+\.\d+\.\d+$/.test(host)) {
    const [a, b] = host.split('.').map(Number)
    return (
      a === 10 || a === 127 ||
      (a === 172 && b >= 16 && b <= 31) ||
      (a === 192 && b === 168) ||
      (a === 169 && b === 254) ||
      a === 0
    )
  }
  if (!host.includes('.')) return true
  return /\.(local|lan|internal|home|intranet)$/.test(host)
}

// status（A 路契约）-> 状态文案。enabled/secret_configured 四组合
// 分开说，不把「未启用」说成「已就绪」，也不把「已配置密钥但未启用」
// 说成故障。tone 与全站状态色一致：ok 绿 / warn 黄（未确认/待办）/
// err 红（明确异常）/ info 蓝。
export function pushStatusView(status) {
  if (!status || typeof status !== 'object') {
    return { tone: 'info', title: '状态未知', detail: '尚未取得推送接收端状态。' }
  }
  const enabled = status.enabled === true
  const secret = status.secret_configured === true
  if (enabled && secret) {
    return {
      tone: 'ok',
      title: '推送接收已启用',
      detail: '密钥已配置（不在页面展示）。在设备侧二选一配置上报地址与密钥后，观察下方「最近接收」确认链路。'
    }
  }
  if (enabled && !secret) {
    return {
      tone: 'err',
      title: '已启用但未配置密钥',
      detail: '接收端缺少 BMPUSHSECRET，设备上报会被拒绝。按下方指引在服务端配置后重启服务。'
    }
  }
  if (!enabled && secret) {
    return {
      tone: 'warn',
      title: '密钥已配置，接收未启用',
      detail: 'BMPUSHSECRET 已设置但接收端未启用；确认启用方式后重启服务，再配置设备侧上报。'
    }
  }
  return {
    tone: 'warn',
    title: '推送接收未启用',
    detail: '尚未配置 BMPUSHSECRET。按下方指引在服务端环境变量中设置强随机密钥并重启服务后，再配置设备侧上报。'
  }
}

export function formatTs(ts) {
  const n = Number(ts)
  if (!Number.isFinite(n) || n <= 0) return '暂无（从未收到）'
  const ms = n < 1e12 ? n * 1000 : n
  return new Date(ms).toLocaleString('zh-CN', { hour12: false })
}

export function heartbeatText(secs) {
  const n = Number(secs)
  if (!Number.isFinite(n) || n <= 0) return '以服务端配置为准'
  if (n < 60) return `${n} 秒`
  if (n % 60 === 0) return `${n / 60} 分钟（${n} 秒）`
  return `${Math.floor(n / 60)} 分 ${n % 60} 秒（${n} 秒）`
}

export function retentionText(days) {
  const n = Number(days)
  if (!Number.isFinite(n) || n <= 0) return '以服务端配置为准'
  return `${n} 天`
}

export function countText(v) {
  const n = Number(v)
  return Number.isFinite(n) && n >= 0 ? String(Math.floor(n)) : '-'
}
