// API-specific success shape guards. A 200 from a proxy/login page is not
// evidence of application success. Check the entire envelope before replacing
// cached data or acknowledging a mutation.
export const isRecord = v => Boolean(v && typeof v === 'object' && !Array.isArray(v))
export const isCount = v => Number.isSafeInteger(v) && v >= 0
export const isId = v => Number.isSafeInteger(v) && v > 0
const records = v => Array.isArray(v) && v.every(isRecord)
const strings = v => Array.isArray(v) && v.every(s => typeof s === 'string')
const invalid = () => { throw new Error('服务响应不完整，操作结果未确认，请刷新核对。') }

export function validatePage(v, row = isRecord) {
  if (!isRecord(v) || v.ok === false || !records(v.items) || !v.items.every(row) ||
      !isCount(v.total) || !isId(v.page) || !isId(v.page_size) || !isCount(v.pages) ||
      v.items.length > v.total || v.items.length > v.page_size) invalid()
  return v
}

export function validateRequestedPage(data, params, row = isRecord) {
  validatePage(data, row)
  const { page, page_size: size, pages, total, items } = data
  if (page !== params.page || size !== params.page_size || pages !== Math.ceil(total / size) ||
      items.length !== Math.min(size, Math.max(0, total - (page - 1) * size))) invalid()
  return data
}

export function validateAuditPage(data, params) {
  return validateRequestedPage(data, params, row => isId(row.id) && isCount(row.ts) &&
    typeof row.action === 'string' && typeof row.user === 'string' &&
    typeof row.ip === 'string' && typeof row.detail === 'string' &&
    (row.device_id === null || Number.isSafeInteger(row.device_id)))
}

export function validateTimelinePage(data, params, calls = false) {
  validateRequestedPage(data, params, row => isId(row.id) && (calls
    ? typeof row.state === 'string' && typeof row.direction === 'string'
    : isCount(row.msg_type) && typeof row.summary === 'string'))
  return { items: data.items, total: data.total, page: data.page, pageSize: data.page_size, pages: data.pages }
}

export function validateTimelineFilters({ deviceId, from, to }) {
  if (deviceId && (!/^\d+$/.test(deviceId) || !isId(Number(deviceId)))) {
    throw new Error('设备 ID 必须为正整数')
  }
  if ([from, to].some(t => t !== '' && !isCount(t))) throw new Error('请选择有效的起止时间')
  if (from !== '' && to !== '' && from > to) throw new Error('开始时间不能晚于结束时间')
}

export function validateInboxPage(v) {
  validatePage(v, r => isId(r.id) && typeof r.is_read === 'boolean' &&
    typeof r.content === 'string' && typeof r.peer === 'string')
  if (!isCount(v.unread_count) || !isCount(v.retention_days)) invalid()
  return v
}

export function validateReadScope(data, query) {
  const s = data.read_scope
  if (!isRecord(s) || s.q !== query || !isCount(s.through_id) || !isCount(s.unread) ||
      !isCount(s.expired) || s.expired > s.unread || s.unread > data.unread_count ||
      s.unread > data.total || (s.through_id === 0) !== (s.unread === 0)) invalid()
  return s
}

export function validateSentPage(v) {
  validatePage(v, r => isId(r.id) && typeof r.content === 'string' &&
    typeof r.phone === 'string' && typeof r.status === 'string' &&
    (r.parts === undefined || records(r.parts)))
  if (!isCount(v.unmatched_count) || !records(v.unmatched_events)) invalid()
  return v
}

export function validateMarkRead(v, all = false) {
  if (!isRecord(v) || v.ok !== true || !isCount(v.unread_count) ||
      (all && !isCount(v.updated))) invalid()
  return v
}

// Report one row for each requested device, even on a truncated response.
// An affirmative result needs operation-specific evidence from that device.
const confirmed = {
  delete: r => r.status === undefined,
  restart: r => ['completed', 'accepted'].includes(r.status),
  sim: r => r.verified === true && r.status === 'verified',
  wifi: (r, ssid) => r.status === 'accepted' && r.ssid_present === true && typeof ssid === 'string' && r.ssid === ssid,
  wifiPreview: r => r.status === 'preview' && typeof r.new_wifi === 'string',
  configRead: r => typeof r.config === 'string' && typeof r.redacted === 'boolean',
  configPreview: r => typeof r.changed === 'boolean' && typeof r.replaced === 'string',
  config: r => r.changed === false || (r.changed === true && isId(r.snapshot_id) && r.rollback === 'not_needed'),
  forward: r => r.status === 'ok',
  otaCheck: r => typeof r.currentVer === 'string' && typeof r.newVer === 'string' &&
    ((r.hasUpdate === false && r.status === 'latest') ||
      (r.hasUpdate === true && r.status === 'update_available' && !!r.newVer.trim()))
}

function unconfirmed(id, row) {
  return { ...row, id, ok: false, status: 'unconfirmed', unconfirmed: true,
    error: '结果未确认，请先核对设备' + (row?.error ? '（' + row.error + '）' : '') }
}

export function normalizeBatchResults(ids, data, kind, expectedValue) {
  const rows = kind === 'configRead' ? data?.configs : kind === 'configPreview' ? data?.previews : data?.results
  const expected = new Set(ids)
  if (!isRecord(data) || !records(rows) || !ids.length || expected.size !== ids.length ||
      rows.some(r => !isId(r.id) || !expected.has(r.id)) ||
      (data.ok !== undefined && typeof data.ok !== 'boolean')) return ids.map(id => unconfirmed(id))
  const byId = new Map()
  for (const r of rows) byId.set(r.id, byId.has(r.id) ? null : r)
  const result = ids.map(id => {
    const r = byId.get(id)
    if (!r || typeof r.ok !== 'boolean' || (r.unconfirmed !== undefined && r.unconfirmed !== false) ||
        ['unknown', 'pending', 'unconfirmed'].includes(r.status)) return unconfirmed(id, r)
    if (r.ok === false) {
      if (['ok', 'accepted', 'completed', 'verified'].includes(r.status)) return unconfirmed(id, r)
      return r
    }
    if (r.error || r.rolled_back || !confirmed[kind]?.(r, expectedValue)) return unconfirmed(id, r)
    return r
  })
  // A contradictory aggregate must never turn the whole batch green.
  if (result.every(r => r.ok) && (data.ok === false ||
      (data.success_count !== undefined && data.success_count !== ids.length) ||
      (data.unconfirmed_count !== undefined && data.unconfirmed_count !== 0) ||
      (data.failure_count !== undefined && data.failure_count !== 0))) {
    return result.map(row => unconfirmed(row.id, row))
  }
  return result
}

export function batchIssues(rows) {
  const unknown = rows.filter(r => r.unconfirmed).length
  const failures = rows.filter(r => !r.ok).length - unknown
  return [unknown && (unknown + ' 台未确认'), failures && (failures + ' 台失败')].filter(Boolean).join('，')
}

export function validPreview(ids, data, rows) {
  return typeof data?.preview_id === 'string' && !!data.preview_id.trim() && data.ok !== false &&
    records(rows) && rows.length === ids.length && ids.length > 0 &&
    ids.every(id => rows.filter(r => r.id === id && !r.unconfirmed).length === 1)
}

export function validateBackupAction(action, v, before = Infinity) {
  if (!isRecord(v) || v.ok !== true) invalid()
  switch (action) {
    case 'list':
      if (!records(v.items) || !v.items.every((r, i) => isId(r.id) &&
          r.id < (i ? v.items[i - 1].id : before) && isCount(r.ts) &&
          typeof r.status === 'string' && typeof r.kind === 'string' && typeof r.restorable === 'boolean') ||
          typeof v.more !== 'boolean' || typeof v.confirmed !== 'boolean' || (v.more && !v.items.length)) invalid()
      break
    case 'compare':
      if (typeof v.changed !== 'boolean' || typeof v.revision !== 'string' || !v.revision ||
          !strings(v.added) || !strings(v.removed) || !strings(v.modified) ||
          !['added', 'removed', 'modified', 'same'].includes(v.templates)) invalid()
      break
    case 'create':
      if (!isId(v.snapshot_id)) invalid()
      break
    case 'restore':
      if (typeof v.changed !== 'boolean' || (v.changed && !isId(v.snapshot_id))) invalid()
      break
    default: invalid()
  }
  return v
}

export const databaseHealthLabels = {
  verified: '校验通过（现行结构）', recoverable: '旧版备份（恢复时需迁移）',
  invalid: '损坏或格式异常', unavailable: '无法校验', unchecked: '未校验'
}
const policy = v => isRecord(v) && [0, 6, 12, 24, 168].includes(v.hours) &&
  Number.isSafeInteger(v.keep) && v.keep >= 1 && v.keep <= 90
export function validateDatabaseReport(v) {
  if (!isRecord(v) || v.ok === false || !policy(v.policy) || !isCount(v.total) ||
      typeof v.policy_invalid !== 'boolean' || typeof v.directory !== 'string' ||
      !records(v.items) || v.items.length > v.total || !v.items.every(r =>
        typeof r.name === 'string' && !!r.name && isCount(r.ts) && isCount(r.size) &&
        typeof r.auto === 'boolean' && Object.hasOwn(databaseHealthLabels, r.health))) invalid()
  return v
}

export function validateDatabaseVerify(v, name) {
  if (!isRecord(v) || v.ok === false || v.name !== name ||
      !Object.hasOwn(databaseHealthLabels, v.health)) invalid()
  return v
}

// New servers identify the exact verified file created by this request.
// An older server may omit the field; only a newly visible, verified manual
// row can then confirm the operation (never rely on a generic success page).
export function validateDatabaseCreate(v, previous) {
  validateDatabaseReport(v)
  if (Object.hasOwn(v, 'created_snapshot')) {
    if (typeof v.created_snapshot !== 'string' || !/^manual-\d+\.sqlite$/.test(v.created_snapshot)) invalid()
    const row = v.items.find(r => r.name === v.created_snapshot)
    if (row && (row.auto || row.health !== 'verified')) invalid()
  } else if (!v.items.some(row => !row.auto && row.health === 'verified' &&
      !previous?.items.some(old => old.name === row.name))) invalid()
  return v
}
