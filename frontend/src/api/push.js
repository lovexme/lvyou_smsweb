// 推送接入 API（D 路 v1.2，独立模块，不改 endpoints.js）。
// 契约（A 路）：GET /api/push/status ->
// { enabled, secret_configured, endpoint, path_endpoint_template,
//   heartbeat_window_secs, retention_days, event_count,
//   inbox_unread, last_received_ts }
// secret 本身永不下发前端，本模块也不缓存任何密钥。
import { api, ensureOk, unwrap } from './client'

export async function fetchPushStatus() {
  const data = ensureOk(unwrap(await api.get('/api/push/status')), '推送状态查询失败')
  if (typeof data?.enabled !== 'boolean' || typeof data?.secret_configured !== 'boolean') {
    throw new Error('推送状态响应不完整，请重新查询')
  }
  return data
}
