// 升级后自动复查（5.9.10）：升级/未确认结果出现后延迟复查版本，避免用户手动点重新检查。
export const OTA_AUTO_RECHECK_MS = 30000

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
  const targets = new Set(ids)
  const validIds = Array.isArray(results) && results.every(row => targets.has(row?.id))
  return checked.map(previous => {
    if (!ids.includes(previous.id)) return previous
    const matches = validIds ? results.filter(row => row.id === previous.id) : []
    const row = matches[0]
    if (matches.length === 1) {
      const upgraded = row.ok === true && row.status === 'upgraded' && row.verified === true &&
        row.readback_status === 'verified' && row.currentVer === previous.newVer &&
        row.newVer === previous.newVer && !isPending(row)
      const latest = row.ok === false && row.status === 'latest' &&
        row.upgrade_triggered === false && row.upgrade_status === 'not_started' && !isPending(row)
      if (upgraded || latest || (row.ok === false && ['pending', 'unknown', 'error', 'failed'].includes(row.status))) {
        return { ...row, hasUpdate: false }
      }
    }
    return {
      id: previous.id, ip: previous.ip, newVer: previous.newVer,
      ok: false, status: 'unknown', pending: true, upgrade_may_have_triggered: true,
      error: '未取得唯一有效的设备结果，请稍后重新检查版本'
    }
  })
}
