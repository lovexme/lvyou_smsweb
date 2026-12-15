// v5.1.1 前端纯逻辑（无 Vue/浏览器依赖，可被 Node 直接测试，
// 见 frontend/tests-v511/）。对应复核 02/03/04/05/06/07/09/10 与
// 界面容量两项；接口契约以协调者冻结版为准：
// - 拨号/挂机 status ∈ accepted|completed|failed|unknown，
//   旧响应无 status 按 unknown（不报完成）；
// - 转发逐台 status ∈ ok|failed|unconfirmed，或 ok + unconfirmed 布尔；
// - 号码 sim_status + available 布尔，available=false 为无卡不可用；
// - 详情 current_wifi/signal/firmware/model/plmn/operator 可能为空。

// ---------- 02 短信请求号复用 ----------

export const SMS_DEDUP_WINDOW_MS = 5000

export function smsFingerprint({ deviceId, slot, phone, content }) {
  return `${deviceId}|${slot}|${phone}|${content}`
}

// pendingByFingerprint: 未决（结果不明/明确失败待重试）尝试，按内容指纹
// 保存 client_request_id 与首次点击时间；内容改走再改回仍复用原号，
// 避免原尝试其实已下发时换号重复发送。
// lastSuccess: 最近一次成功指纹 + 其首次点击时间，5s 拦截从首次点击起算
// （不是从收到成功响应起算）。
export function createSmsSendState() {
  return { pendingByFingerprint: {}, lastSuccess: null }
}

// 决定本次点击如何发：
// - 同指纹已有未决尝试且非 forceNew：原样重试，复用同一请求号
//   （后端按号去重，安全；不受 5s 拦截，因为不是新发送）；
// - 同指纹刚成功且距首次点击 <5s 且非 forceNew：拦截；
// - 其余（首次、内容已改动、forceNew 明确再次发送）：生成新号并登记
//   未决尝试，firstClickedAt = 本次点击时刻。
export function planSmsAttempt(state, fingerprint, now, genId, { forceNew = false } = {}) {
  const pending = state.pendingByFingerprint[fingerprint]
  if (pending && !forceNew) {
    return {
      action: 'send',
      clientRequestId: pending.clientRequestId,
      firstClickedAt: pending.firstClickedAt,
      reused: true
    }
  }
  if (
    !forceNew &&
    state.lastSuccess &&
    state.lastSuccess.fingerprint === fingerprint &&
    now - state.lastSuccess.firstClickedAt < SMS_DEDUP_WINDOW_MS
  ) {
    return { action: 'blocked', reason: 'dedup-window', reused: false }
  }
  const clientRequestId = genId()
  state.pendingByFingerprint[fingerprint] = {
    clientRequestId,
    firstClickedAt: now,
    previous: pending,
    outcome: 'in-flight'
  }
  return { action: 'send', clientRequestId, firstClickedAt: now, reused: false }
}

// outcome: 'success' 清未决状态并登记 lastSuccess（锚点=首次点击）；
// 'unknown'/'failed' 保留未决尝试，原样重试复用原号，只有内容改动或
// 明确「再次发送」(forceNew) 才换新号。
export function markSmsOutcome(state, fingerprint, outcome, now) {
  const pending = state.pendingByFingerprint[fingerprint]
  if (outcome === 'not_dispatched') {
    // 明确重发被拒绝时，仍要保留上一条可能已下发的请求供查询。
    if (pending?.previous) state.pendingByFingerprint[fingerprint] = pending.previous
    else delete state.pendingByFingerprint[fingerprint]
    return
  }
  if (pending) delete pending.previous
  if (outcome === 'success') {
    state.lastSuccess = {
      fingerprint,
      firstClickedAt: pending ? pending.firstClickedAt : now
    }
    delete state.pendingByFingerprint[fingerprint]
    return
  }
  if (pending) pending.outcome = outcome
}

export function smsPendingOutcome(state, fingerprint) {
  const pending = state.pendingByFingerprint[fingerprint]
  return pending ? pending.outcome : null
}

// 超时/断网/5xx：请求可能已到达设备，结果不明；4xx 为明确拒绝。
// v5.2.1 P1-13：先读 body status——后端明确失败也走 502 并带
// status=failed，只看 HTTP 码会把明确失败误报未确认（拨号/挂机
// 同理）。body status=failed/accepted/completed/sent/delivered/
// dispatched 都是确定结果；unknown/pending/unconfirmed 为不明。
export function isUnknownSmsError(e) {
  if (!e) return true
  const bodyStatus = e.response && e.response.data && e.response.data.status
  if (bodyStatus === 'unknown' || bodyStatus === 'pending' || bodyStatus === 'unconfirmed') {
    return true
  }
  if (
    bodyStatus === 'not_dispatched' ||
    bodyStatus === 'failed' ||
    bodyStatus === 'accepted' ||
    bodyStatus === 'completed' ||
    bodyStatus === 'dispatched' ||
    bodyStatus === 'sent' ||
    bodyStatus === 'delivered'
  ) {
    return false
  }
  if (e.code === 'ECONNABORTED' || /timeout/i.test(e.message || '')) return true
  const status = e.response && e.response.status
  if (!status) return true
  return status >= 500
}

export function isTimeoutError(e) {
  return !!(e && (e.code === 'ECONNABORTED' || /timeout/i.test(e.message || '')))
}

// ---------- 03 拨号/挂机状态文案 ----------

const CALL_STATUSES = new Set(['accepted', 'completed', 'failed', 'unknown'])

// data 为拨号/挂机响应体；kind: 'dial' | 'hangup'；targetLabel 如
// 「设备 #12 · SIM1」（挂机目标快照，切换发送卡不影响已发起目标展示）。
// 返回 { status, text, tone }，tone ∈ ok|warn|err。
// 拨号 completed 只代表拨号命令执行完成，不得写对方已接通。
export function callStatusView(data, kind, targetLabel = '') {
  const body = data || {}
  let status = CALL_STATUSES.has(body.status) ? body.status : null
  if (!status) {
    // 旧响应无 status：ok:false 是明确失败信号；其余一律 unknown，
    // 不把「已受理/无结果」报成完成。
    status = body.ok === false ? 'failed' : 'unknown'
  }
  const verb = kind === 'hangup' ? '挂机' : '拨号'
  const target = targetLabel ? `（目标：${targetLabel}）` : ''
  const deviceMsg =
    body.device_type !== undefined && body.device_type !== null && body.device_type !== ''
      ? `（设备消息 type=${body.device_type}${body.device_code !== undefined && body.device_code !== null && body.device_code !== '' ? ' code=' + body.device_code : ''}）`
      : ''
  const detail = body.detail || body.error || ''
  let text
  let tone
  if (status === 'accepted') {
    text = `${verb}已受理，等待确认${target}${deviceMsg}`
    tone = 'warn'
  } else if (status === 'completed') {
    text =
      kind === 'hangup'
        ? `挂机执行完成${target}${deviceMsg}`
        : `拨号命令执行完成（不代表对方已接通）${target}${deviceMsg}`
    tone = 'ok'
  } else if (status === 'failed') {
    text = `${verb}明确失败${target}${detail ? '：' + detail : ''}${deviceMsg}`
    tone = 'err'
  } else {
    text =
      kind === 'hangup'
        ? `挂机结果未知${target}，通话可能仍在进行，请核对后重试${deviceMsg}`
        : `拨号结果未知${target}，请核对设备/通话状态，勿假定已拨通${deviceMsg}`
    tone = 'warn'
  }
  return { status, text, tone }
}

// ---------- 04 转发逐台结果 ----------

// 兼容两种契约读法：status ∈ ok|failed|unconfirmed，或 ok + unconfirmed
// 布尔。unconfirmed 优先于 ok：未确认绝不计入成功。
export function forwardResultKind(r) {
  if (!r || typeof r !== 'object') return 'failed'
  if (r.status === 'unconfirmed' || r.unconfirmed === true) return 'unconfirmed'
  if (r.status === 'ok') return 'ok'
  if (r.status === 'failed') return 'failed'
  return r.ok === true ? 'ok' : 'failed'
}

export function forwardResultLabel(r) {
  const kind = forwardResultKind(r)
  if (kind === 'ok') return '成功（已确认）'
  if (kind === 'unconfirmed') {
    return '未确认' + (r && r.error ? '：' + r.error : '（设备未给出成功证据）')
  }
  return (r && r.error) || '转发配置失败'
}

export function countForwardResults(results) {
  const list = Array.isArray(results) ? results : []
  let ok = 0
  let unconfirmed = 0
  let failed = 0
  for (const r of list) {
    const kind = forwardResultKind(r)
    if (kind === 'ok') ok++
    else if (kind === 'unconfirmed') unconfirmed++
    else failed++
  }
  return { ok, unconfirmed, failed, total: list.length }
}

// ---------- 05 无卡号码 ----------

// available 布尔为权威字段；旧响应缺字段时退回 sim_status 文本判断，
// 两者都缺则视为可用（不误杀历史数据）。无卡只移出发送候选，
// 号码列表仍保留展示并打不可用标记。
export function isNumberAvailable(n) {
  if (!n || typeof n !== 'object') return false
  if (typeof n.available === 'boolean') return n.available
  const s = String(n.sim_status || n.simStatus || '')
  if (/nosim|no_sim|no-sim|无卡|未插卡/i.test(s)) return false
  return true
}

export function numberAvailabilityLabel(n) {
  const simStatus = (n && (n.sim_status || n.simStatus)) || ''
  if (!isNumberAvailable(n)) {
    return simStatus ? `无卡/不可用（${simStatus}）` : '无卡/不可用'
  }
  return simStatus ? `可用（${simStatus}）` : '可用'
}

// ---------- 06 详情字段 ----------

function firstNonEmpty(...values) {
  for (const v of values) {
    if (v !== undefined && v !== null && v !== '') return v
  }
  return ''
}

// 详情字段可能在顶层或 device 内，兼容旧字段名；型号与固件分开、
// PLMN 与运营商分开，缺失显示 '-' 不编造。
export function detailFields(detail) {
  const root = detail || {}
  const d = root.device || {}
  const signal = firstNonEmpty(root.signal, d.signal, d.wifiDbm, root.wifiDbm)
  return {
    model: firstNonEmpty(root.model, d.model) || '-',
    firmware: firstNonEmpty(root.firmware, d.firmware, d.firmwareVersion, root.firmwareVersion) || '-',
    currentWifi:
      firstNonEmpty(root.current_wifi, d.current_wifi, d.wifiName, root.wifiName, d.ssid) || '-',
    signal: signal === '' ? '-' : signal,
    plmn:
      firstNonEmpty(
        root.plmn,
        d.plmn,
        [d.plmn1, d.plmn2].filter(Boolean).join(' / ') || '',
        [root.plmn1, root.plmn2].filter(Boolean).join(' / ') || ''
      ) || '-',
    operator:
      firstNonEmpty(root.operator, d.operator, d.sim1operator, root.sim1operator) || '-'
  }
}

// ---------- 07 删除 WiFi 回读核对 ----------

export function wifiSsidOf(item) {
  if (typeof item === 'string') return item
  if (!item || typeof item !== 'object') return ''
  return item.ssid || item.SSID || item.name || item.wifiName || item.current_wifi || ''
}

// 设备对 SSID 大小写的匹配规则未确认：按大小写不敏感保守比对
// （不 trim，首尾空格可能是 SSID 本身）。宁可把仅大小写不同的
// 残留报「未确认」，也不误报「已删除」。
export function wifiStillPresent(list, ssid) {
  const target = String(ssid || '').toLowerCase()
  if (!target || !Array.isArray(list)) return false
  return list.some(item => wifiSsidOf(item).toLowerCase() === target)
}

export function isCurrentWifiSsid(ssid, currentWifi) {
  if (!ssid || !currentWifi) return false
  return String(ssid).toLowerCase() === String(currentWifi).toLowerCase()
}

// ---------- 09 OTA 阶段文案 ----------

// phase: checking|checked|check-failed|rechecking|rechecked|
//        upgrading|upgrade-done|upgrade-unknown|upgrade-rejected
// launched: 是否已实际下发升级请求。check 阶段失败/超时绝不说
// 「升级已触发/设备重启中」。
export function otaPhaseMessage(phase, { launched = false, detail = '' } = {}) {
  switch (phase) {
    case 'checking':
      return '正在检查版本（尚未发起升级）...'
    case 'checked':
      return '版本检查完成，尚未发起升级。'
    case 'check-failed':
      return detail
        ? `检查失败，未发起升级：${detail}`
        : '检查失败，未发起升级。'
    case 'check-timeout':
      return '检查超时，未发起升级（本次仅检查版本，升级请求未下发）。'
    case 'rechecking':
      return '升级已下发，正在回读检查版本...'
    case 'rechecked':
      return '升级后回读检查完成，结果见下表。'
    case 'recheck-failed':
      return detail
        ? `升级后回读检查失败，升级此前已下发、结果未确认：${detail}`
        : '升级后回读检查失败，升级此前已下发、结果未确认。'
    case 'recheck-timeout':
      return '升级后回读检查超时，升级此前已下发、结果未确认，请稍后重新检查，勿重复升级。'
    case 'upgrading':
      return '升级请求下发中（已实际发起升级）...'
    case 'upgrade-done':
      return '升级请求已下发并返回逐台结果，未确认台请稍后重新检查版本。'
    case 'upgrade-unknown':
      return detail
        ? `升级请求已下发但结果未确认：${detail}。请稍后重新检查版本，勿重复升级。`
        : '升级请求已下发但结果未确认，请稍后重新检查版本，勿重复升级。'
    case 'upgrade-rejected':
      return detail
        ? `升级请求被拒绝，未下发到设备：${detail}`
        : '升级请求被拒绝，未下发到设备。'
    default:
      return launched ? '升级已下发，结果见下表。' : ''
  }
}

// ---------- 10 分页夹紧 ----------

// 删除后总页数变少时把页码夹到末页：101 台每页 100，第 2 页删 1 台
// 剩 100，clampPage(2, 100, 100) = 1，重取第 1 页显示 100 台，
// 而不是停在空的第 2 页显示 0 台。
export function clampPage(page, total, pageSize) {
  const size = Math.max(1, Math.floor(Number(pageSize)) || 100)
  const pages = Math.max(1, Math.ceil((Number(total) || 0) / size))
  const target = Math.floor(Number(page)) || 1
  return Math.max(1, Math.min(pages, target))
}

// ---------- 容量：全选与批量上限 64 共存 ----------

// 规则（本页范围，不动其他页已选）：
// - 本页全部已选 -> 取消本页已选；
// - 已达上限且本页有已选、再点也加不进任何一台 -> 取消本页已选
//   （如每页 100 台上限 64：首点选满 64，再点取消这 64）；
// - 已达上限且本页无已选 -> blocked，不清其他页选择；
// - 其余 -> 补选本页未选直至上限，skipped 为因上限未选台数。
export function planToggleSelectAll(selectedIds, visibleIds, max) {
  const selected = [...selectedIds]
  const selectedSet = new Set(selected)
  const visible = [...visibleIds]
  const visibleSelected = visible.filter(id => selectedSet.has(id))
  const allVisibleSelected = visible.length > 0 && visibleSelected.length === visible.length
  const atCap = selected.length >= max

  if (allVisibleSelected || (atCap && visibleSelected.length > 0)) {
    const remove = new Set(visibleSelected)
    return {
      action: 'deselect-visible',
      selectedIds: selected.filter(id => !remove.has(id)),
      removed: visibleSelected.length,
      added: 0,
      skipped: 0
    }
  }
  if (atCap) {
    return { action: 'blocked', selectedIds: selected, removed: 0, added: 0, skipped: visible.length }
  }
  const merged = new Set(selected)
  let added = 0
  let skipped = 0
  for (const id of visible) {
    if (merged.has(id)) continue
    if (merged.size >= max) {
      skipped++
      continue
    }
    merged.add(id)
    added++
  }
  return { action: 'select-visible', selectedIds: Array.from(merged), removed: 0, added, skipped }
}
