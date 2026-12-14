// v1.2 C路：事件中心 / 通话记录 API（后端 src/events_routes.rs）。
// 独立模块，不改 endpoints.js（D路所有）。错误文案归一化复用
// endpoints.apiErrorText，避免两套口径。
import { api } from './client'
import { apiErrorText } from './endpoints'

export { apiErrorText }

const T_NORMAL = { timeout: 30000 }

function cleanParams(params) {
  const out = {}
  for (const [k, v] of Object.entries(params || {})) {
    if (v === undefined || v === null || v === '') continue
    out[k] = v
  }
  return out
}

// GET /api/events?page&page_size&device_id&type&from&to&q
// 返回分页信封 {items,total,page,page_size,pages}；raw 默认不返回，
// 本模块不请求 raw（事件中心只展示 summary，脱敏口径后端保证）。
export async function fetchEvents({
  page = 1,
  pageSize = 50,
  deviceId = '',
  type = '',
  from = '',
  to = '',
  q = ''
} = {}) {
  const params = cleanParams({
    page: Math.max(1, Math.floor(Number(page)) || 1),
    page_size: Math.min(1000, Math.max(1, Math.floor(Number(pageSize)) || 50)),
    device_id: deviceId,
    type,
    from,
    to,
    q: typeof q === 'string' ? q.trim() : q
  })
  const resp = await api.get('/api/events', { params, ...T_NORMAL })
  const data = resp.data || {}
  return {
    items: data.items || [],
    total: data.total || 0,
    page: data.page || params.page,
    pageSize: data.page_size || params.page_size,
    pages: data.pages || 0
  }
}

// GET /api/calls?page&page_size&device_id&direction&state[&q&from&to]
export async function fetchCalls({
  page = 1,
  pageSize = 50,
  deviceId = '',
  direction = '',
  state = '',
  from = '',
  to = '',
  q = ''
} = {}) {
  const params = cleanParams({
    page: Math.max(1, Math.floor(Number(page)) || 1),
    page_size: Math.min(1000, Math.max(1, Math.floor(Number(pageSize)) || 50)),
    device_id: deviceId,
    direction,
    state,
    from,
    to,
    q: typeof q === 'string' ? q.trim() : q
  })
  const resp = await api.get('/api/calls', { params, ...T_NORMAL })
  const data = resp.data || {}
  return {
    items: data.items || [],
    total: data.total || 0,
    page: data.page || params.page,
    pageSize: data.page_size || params.page_size,
    pages: data.pages || 0
  }
}

// ---------- 展示文案（纯函数，视图与测试共用） ----------

export const EVENT_TYPE_LABELS = {
  100: 'WiFi 已联网',
  101: 'SIM1 已联网',
  102: 'SIM2 已联网',
  202: 'SIM 基站注册',
  203: 'SIM IMSI 上报',
  204: 'SIM 已就绪',
  205: 'SIM 已弹出',
  206: 'SIM 状态',
  207: 'SIM 状态',
  208: 'SIM 状态',
  209: 'SIM 错误',
  301: '通讯模组异常',
  401: '命令已收到',
  402: '命令已处理',
  501: '新短信',
  502: '短信外发成功',
  503: '短信送达报告',
  601: '来电振铃',
  602: '来电接通',
  603: '来电挂断',
  620: '去电拨号',
  621: '去电振铃',
  622: '去电接通',
  623: '去电挂断',
  641: '通话本地按键',
  642: '通话远程按键',
  683: 'AMR 播放成功',
  685: 'AMR 播放结束',
  687: 'TTS 播放成功',
  689: 'TTS 播放结束',
  695: '录音上报成功',
  696: '录音上报失败',
  998: '设备心跳'
}

export function eventTypeLabel(msgType) {
  const t = Number(msgType)
  return EVENT_TYPE_LABELS[t] || `消息 ${t || '?'}`
}

export const CALL_STATE_LABELS = {
  dialing: '拨号中',
  ringing: '振铃中',
  answered: '通话中',
  ended: '已结束',
  failed: '失败'
}

export function callStateLabel(state) {
  return CALL_STATE_LABELS[state] || state || '未知'
}

export function directionLabel(direction) {
  if (direction === 'incoming') return '来电'
  if (direction === 'outgoing') return '去电'
  return direction || '未知'
}

// 时长文案：未接通（ended 且 duration=0 且无 answered）与进行中区分。
export function durationLabel(call) {
  if (!call) return '-'
  const secs = Number(call.duration_secs) || 0
  if (call.state === 'ended' && !call.answered_ts) return '未接通'
  if (call.state === 'failed') return '-'
  if (call.state !== 'ended' && secs === 0) return '-'
  const m = Math.floor(secs / 60)
  const s = secs % 60
  return m > 0 ? `${m}分${s}秒` : `${s}秒`
}

export function formatTs(ts) {
  const n = Number(ts) || 0
  if (!n) return '-'
  const d = new Date(n * 1000)
  const pad = (v) => String(v).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ` +
    `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
}
