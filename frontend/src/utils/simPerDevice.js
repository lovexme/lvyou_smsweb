// SIM 批量逐台编辑（5.9.10 第三阶段）：纯函数，便于单测。
// 后端 /api/devices/batch/sim 只接受「整批同一个 sim1/sim2」，
// 逐台编辑在前端把改动按 (sim1, sim2) 分组，同组共用一次批量请求。
export const SIM_PHONE_RE = /^\+?[0-9]{5,15}$/

export function simRowOf(id, device, label) {
  const sim1 = (device && device.sims && device.sims.sim1 && device.sims.sim1.number) || ''
  const sim2 = (device && device.sims && device.sims.sim2 && device.sims.sim2.number) || ''
  const name = label || (device && (device.alias || device.ip)) || `#${id}`
  return { id, label: name, sim1, sim2, orig1: sim1, orig2: sim2 }
}

export function buildSimRows(ids, devices, labels = {}) {
  const byId = new Map((devices || []).map(d => [d.id, d]))
  return (ids || []).map(id => simRowOf(id, byId.get(id), labels[id]))
}

// 差异规则：与原值相同=不变（不下发）、留空=清空、其它=修改。
export function simChangePlan(rows) {
  const pending = []
  for (const row of rows || []) {
    const sim1 = String(row.sim1 ?? '').trim()
    const sim2 = String(row.sim2 ?? '').trim()
    const c1 = sim1 === String(row.orig1 ?? '').trim() ? null : sim1
    const c2 = sim2 === String(row.orig2 ?? '').trim() ? null : sim2
    if (c1 === null && c2 === null) continue
    if ((c1 && !SIM_PHONE_RE.test(c1)) || (c2 && !SIM_PHONE_RE.test(c2))) {
      return { pending: [], error: `${row.label} 的号码格式不正确（5-15 位数字，可带 + 前缀）` }
    }
    pending.push({ id: row.id, label: row.label, sim1: c1, sim2: c2 })
  }
  return { pending, error: '' }
}

export function simSlotBody(value) {
  if (value === null) return { action: 'keep' }
  if (value === '') return { action: 'clear' }
  return { action: 'set', number: value }
}

export function groupSimChanges(pending) {
  const groups = new Map()
  for (const p of pending || []) {
    const key = JSON.stringify([p.sim1, p.sim2])
    if (!groups.has(key)) groups.set(key, { sim1: p.sim1, sim2: p.sim2, ids: [] })
    groups.get(key).ids.push(p.id)
  }
  return [...groups.values()].map(g => ({
    device_ids: g.ids,
    sim1: simSlotBody(g.sim1),
    sim2: simSlotBody(g.sim2)
  }))
}

export function simChangeSummary(pending, limit = 5) {
  const part = (slot, value) =>
    value === null ? `${slot} 不变` : value === '' ? `${slot} 清空` : `${slot} 改为 ${value}`
  const items = pending || []
  const shown = items.slice(0, limit).map(p => `${p.label}：${part('SIM1', p.sim1)}，${part('SIM2', p.sim2)}`)
  return shown.join('；') + (items.length > limit ? ` 等 ${items.length} 台` : '')
}
