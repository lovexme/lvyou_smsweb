// v5.2.1 D 路前端纯逻辑（无 Vue/浏览器依赖，Node 测试见
// frontend/tests-v521/）：
// - P1-13 短信状态文案：按后端 data.status 分文案，catch 先读
//   body status；明确失败不报未确认、受理不报已发送；
// - P1-1 确认门接线：confirm:true 载荷与增强转发 preview_id 门。

import { isUnknownSmsError } from './v511.js'

// 后端短信 status 全集（comm_routes 下发响应 + sms_sent 状态机）：
// dispatched 已下发设备 / accepted 设备受理（等 502 提交运营商）/
// sent 已提交运营商（502）/ delivered 已送达（503）/
// failed 明确失败 / unknown 结果未知 / pending 处理中未确认。
export const SMS_STATUSES = new Set([
  'not_dispatched',
  'dispatched',
  'accepted',
  'sent',
  'delivered',
  'failed',
  'unknown',
  'pending',
  'unconfirmed'
])

const _SUCCESS_STATUSES = new Set(['dispatched', 'accepted', 'sent', 'delivered'])

// status -> { outcome, text, tone }。outcome 决定表单/请求号去留：
// success 清表单；failed/unknown 保留表单与请求号（原样重试复用）。
// 受理（accepted）只说已受理，绝不说已发送；sent 才说已发送，
// delivered 才说已送达。
function _viewForStatus(status, body) {
  const detail = (body && (body.detail || body.error)) || ''
  const dedup = body && body.deduplicated ? '（防重复，未重复下发）' : ''
  switch (status) {
    case 'not_dispatched':
      return {
        status,
        outcome: status,
        tone: 'err',
        text: `本次短信未下发。${detail || '请检查发送参数后重试。'}`
      }
    case 'dispatched':
      return {
        status,
        outcome: 'success',
        tone: 'info',
        text: `短信已下发设备${dedup}，等待设备受理确认；最终状态见发送记录`
      }
    case 'accepted':
      return {
        status,
        outcome: 'success',
        tone: 'info',
        text: `短信已受理${dedup}：设备已接受，等待提交运营商确认（尚未确认发送/送达），最终状态见发送记录`
      }
    case 'sent':
      return {
        status,
        outcome: 'success',
        tone: 'ok',
        text: `短信已发送${dedup}：已提交运营商，等待送达确认；最终状态见发送记录`
      }
    case 'delivered':
      return {
        status,
        outcome: 'success',
        tone: 'ok',
        text: `短信已送达${dedup}`
      }
    case 'failed':
      return {
        status,
        outcome: 'failed',
        tone: 'err',
        text:
          `发送明确失败${detail ? '：' + detail : ''}` +
          '（表单已保留，原样重试复用同一请求号）'
      }
    case 'pending':
    case 'unconfirmed':
      return {
        status,
        outcome: 'unknown',
        tone: 'warn',
        text:
          '发送结果未确认（仍在处理/等待确认）：表单已保留，' +
          '原样重试将复用同一请求号，不会重复下发'
      }
    case 'unknown':
    default:
      return {
        status: 'unknown',
        outcome: 'unknown',
        tone: 'warn',
        text:
          '发送结果未确认：短信可能已下发，表单已保留；' +
          '原样重试将复用同一请求号，不会重复下发'
      }
  }
}

// 成功响应体（HTTP 200）-> 文案视图。无 status 的旧响应：
// ok:false 是明确失败；ok:true 也只报未知（不把无证据报已发送），
// 保留表单与请求号，原样重试由后端按号回放真实结果。
export function smsStatusView(data) {
  const body = data || {}
  if (SMS_STATUSES.has(body.status)) return _viewForStatus(body.status, body)
  if (body.ok === false) return _viewForStatus('failed', body)
  return {
    status: 'unknown',
    outcome: 'unknown',
    tone: 'warn',
    text:
      '发送结果未知：服务端未返回发送状态，无法确认是否已发送；' +
      '表单已保留，原样重试将复用同一请求号，不会重复下发'
  }
}

// catch 路径：先读 body status（后端 502 明确失败带 status=failed、
// 结果不明带 status=unknown），body 有明确状态就以它为准，不看
// HTTP 码猜；body 无 status 才退回超时/断网/5xx=未确认、4xx=失败。
export function smsErrorView(e, { resending = false } = {}) {
  const body = (e && e.response && e.response.data) || null
  // A deduplicated conflict describes the earlier request. Restore its id
  // only when the server explicitly ruled out dispatching the new attempt.
  if (resending && e?.response?.status === 409 && body?.deduplicated === true &&
      body.dispatched === false && ['pending', 'unknown'].includes(body.status)) {
    return _viewForStatus('not_dispatched', body)
  }
  if (body && SMS_STATUSES.has(body.status)) return _viewForStatus(body.status, body)
  if (body && body.ok === false) return _viewForStatus('failed', body)
  if (isUnknownSmsError(e)) {
    return {
      status: 'unknown',
      outcome: 'unknown',
      tone: 'warn',
      text:
        '发送结果未确认（超时/网络错误）：短信可能已下发，表单已保留；' +
        '原样重试将复用同一请求号，不会重复下发。如确认要再发一条，请点「再次发送」'
    }
  }
  const detail = (body && (body.detail || body.error)) || ''
  const httpStatus = e && e.response && e.response.status
  return {
    status: 'failed',
    outcome: 'failed',
    tone: 'err',
    text:
      `发送明确失败${detail ? '：' + detail : httpStatus ? `（HTTP ${httpStatus}）` : ''}` +
      '（表单已保留，原样重试复用同一请求号）'
  }
}

export function isSmsSuccessStatus(status) {
  return _SUCCESS_STATUSES.has(status)
}

// 清空短信发送状态机（会话失效/登出时调用）：未决尝试含内容指纹
// （号码+正文）与请求号，必须随会话一起清，防跨账号残留/复用。
export function resetSmsSendState(state) {
  if (!state || typeof state !== 'object') return
  state.pendingByFingerprint = {}
  state.recentSuccess?.clear()
  if ('lastSuccess' in state) state.lastSuccess = null
}

// ---------- P1-1 确认门 ----------

// 普通转发/SIM 批量/批量删除：调用方已过确认弹窗后，载荷统一
// 带 confirm:true（后端无 confirm 整批 400、设备零请求）。
// 不改原对象，避免快照被顺带污染。
export function withConfirm(payload) {
  return { ...(payload || {}), confirm: true }
}

// 增强转发执行门：必须有预览且 preview_id 非空、预览未失效、
// 尚未执行出结果。无 preview_id 时执行按钮禁用且 doExecute 拦截，
// 不发无预览执行请求（后端亦强制，见 A 路）。
export function enhancedForwardCanExecute({ preview, previewStale, results } = {}) {
  if (!preview || previewStale) return false
  if (Array.isArray(results) && results.length) return false
  const id = preview.preview_id
  return typeof id === 'string' ? id.trim() !== '' : Boolean(id)
}
