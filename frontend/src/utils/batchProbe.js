// The selection is a snapshot. A session change stops new work and ignores late replies.
export async function probeSelection(ids, ping, active, progress) {
  const queue = Array.from(new Set(ids))
  const failed = []
  let finished = 0
  async function worker() {
    while (queue.length && active()) {
      const id = queue.shift()
      let ok = false
      try { ok = (await ping(id))?.data?.ok === true } catch { /* count as unconfirmed */ }
      if (!active()) return
      if (!ok) failed.push(id)
      progress(++finished)
    }
  }
  await Promise.all(Array.from({ length: Math.min(queue.length, 4) }, worker))
  return { finished, failed }
}
