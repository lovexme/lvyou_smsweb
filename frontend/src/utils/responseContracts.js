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

export function validateInboxPage(v) {
  validatePage(v, r => isId(r.id) && typeof r.is_read === 'boolean' &&
    typeof r.content === 'string' && typeof r.peer === 'string')
  if (!isCount(v.unread_count) || !isCount(v.retention_days)) invalid()
  return v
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

export function validateBackupAction(action, v) {
  if (!isRecord(v) || v.ok !== true) invalid()
  switch (action) {
    case 'list':
      if (!records(v.items) || !v.items.every(r => isId(r.id) && isCount(r.ts) &&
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
