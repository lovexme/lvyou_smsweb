// v1.2 B 路：短信收件箱 + 发送记录 API（自有模块，不改 endpoints.js）。
// 后端：src/inbox_routes.rs。登录态/CSRF 由 client.js 拦截器统一处理。
// 禁批量导出：本模块不提供任何导出函数，UI 亦无导出入口。
import { api, ensureOk, errText, unwrap } from './client'
import { validateRequestedPage, validateInboxPage, validateSentPage, validateMarkRead, validateReadScope } from '../utils/responseContracts'

const T_NORMAL = { timeout: 30000 }

export { errText }

// 发送状态文案/色调（与后端状态机一致）：
// pending 等待确认 → accepted 已受理 → sent 已提交（502 已提交
// 运营商）→ delivered 已送达（503）/ failed 失败；unknown 未知。
export const SENT_STATUS_META = {
  pending: { label: '等待确认', tone: 'muted' },
  accepted: { label: '已受理', tone: 'info' },
  sent: { label: '已提交运营商', tone: 'info' },
  delivered: { label: '已送达', tone: 'ok' },
  failed: { label: '失败', tone: 'err' },
  unknown: { label: '未知', tone: 'warn' }
}

export function sentStatusMeta(status) {
  return SENT_STATUS_META[status === 'dispatched' ? 'pending' : status] || { label: status || '未知', tone: 'warn' }
}

function cleanParams(params) {
  const out = {}
  for (const [k, v] of Object.entries(params || {})) {
    if (v === undefined || v === null || v === '') continue
    out[k] = v
  }
  return out
}

// GET /api/inbox?page&page_size&q&device_id&unread
// -> {items,total,page,page_size,pages,unread_count,retention_days}
export async function listInbox(params = {}) {
  const resp = await api.get('/api/inbox', { ...T_NORMAL, params: cleanParams(params) })
  const data = validateInboxPage(unwrap(resp))
  validateRequestedPage(data, { page: params.page ?? 1, page_size: params.page_size ?? 20 })
  if (params.read_scope) validateReadScope(data, params.q || '')
  return data
}

// POST /api/inbox/{id}/read -> {ok, unread_count}
export async function markInboxRead(id) {
  const resp = await api.post(`/api/inbox/${encodeURIComponent(id)}/read`, undefined, T_NORMAL)
  return validateMarkRead(ensureOk(unwrap(resp), '标记已读失败'))
}

// Old servers must reject this path rather than applying a global mark-all.
export async function markMatchingRead(scope) {
  const resp = await api.post('/api/inbox/read-matching', scope, T_NORMAL)
  const data = validateMarkRead(ensureOk(unwrap(resp), '批量标记已读失败'), true)
  if (data.updated !== scope.unread) throw new Error('标记数量不符，请刷新核对')
  return data
}

// GET /api/sms/sent?page&page_size&q&device_id&status
// -> {items,total,page,page_size,pages,unmatched_count,unmatched_events}
export async function listSent(params = {}) {
  const resp = await api.get('/api/sms/sent', { ...T_NORMAL, params: cleanParams(params) })
  return validateRequestedPage(validateSentPage(unwrap(resp)), {
    page: params.page ?? 1, page_size: params.page_size ?? 20
  })
}
