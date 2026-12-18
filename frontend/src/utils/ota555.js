export function isPending(row) {
  return row.status === 'pending' || row.status === 'unknown' || row.pending === true
}

export function canUpgrade(row) {
  return row.ok === true && row.hasUpdate === true && row.status !== 'upgraded' && !isPending(row) &&
    typeof row.newVer === 'string' && !!row.newVer.trim() && row.currentVer !== row.newVer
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
