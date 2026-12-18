// Accept exactly one check result for each requested device. Missing or duplicate
// rows must not be interpreted as a fresh, actionable firmware confirmation.
export function checkedRows(ids, results) {
  const byId = new Map()
  for (const row of results) {
    if (!row || !Number.isSafeInteger(row.id)) continue
    byId.set(row.id, byId.has(row.id) ? null : row)
  }
  return ids.map(id => byId.get(id) ?? {
    id, ok: false, hasUpdate: false, status: 'failed',
    error: '未取得唯一有效的设备检查结果'
  })
}

export function isPending(row) {
  return row.status === 'pending' || row.status === 'unknown' || row.pending === true
}

export function canUpgrade(row) {
  return row.ok === true && row.hasUpdate === true && row.status !== 'upgraded' && !isPending(row) &&
    typeof row.newVer === 'string' && !!row.newVer.trim() && String(row.currentVer ?? '').trim() !== row.newVer.trim()
}

export function pendingText(row) {
  if (row.upgrade_status === 'not_started') return '版本检查未确认，未触发升级'
  if (row.upgrade_triggered) return '设备已受理，等待回读'
  return '升级是否已触发尚未确认'
}

// A missing, duplicate or malformed per-device result must consume its previous confirmation.
export function mergeUpgradeResults(checked, ids, results) {
  return checked.map(previous => {
    if (!ids.includes(previous.id)) return previous
    const matches = results.filter(row => row?.id === previous.id)
    const row = matches[0]
    if (matches.length === 1 && ['upgraded','latest','pending','unknown','error','failed'].includes(row.status)) {
      return { ...row, hasUpdate: false }
    }
    return {
      id: previous.id, ip: previous.ip, newVer: previous.newVer,
      ok: false, status: 'unknown', pending: true, upgrade_may_have_triggered: true,
      error: '未取得唯一有效的设备结果，请稍后重新检查版本'
    }
  })
}
