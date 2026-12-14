// 并发标记或保留期清理可能让请求页消失。正常情况一次请求，越界时重取末页。
export async function fetchVisiblePage(fetchPage, params, isCurrent) {
  let page = Math.max(1, params.page)
  for (;;) {
    const data = await fetchPage({ ...params, page })
    if (!isCurrent()) return null
    const last = Math.max(1, Number(data.pages) || 1)
    if (page <= last || !data.total) return { data, page: Math.min(page, last) }
    page = last
  }
}

export function segmentMeta(part) {
  if (part.status === 'delivered') return { tone: 'ok', label: '已送达' }
  if (part.status === 'failed') return { tone: 'err', label: '失败' }
  return { tone: 'warn', label: part.smsSt == null ? '等回执' : '投递中' }
}

export function segmentLabel(parts) {
  const ok = parts.filter(p => p.status === 'delivered').length
  const failed = parts.filter(p => p.status === 'failed').length
  return `已送达 ${ok}/${parts.length} 段` + (failed ? ` · ${failed} 段失败` : '')
}

// 仅在前台定时更新，回到页面时立即补一次。
export function startVisiblePoll(refresh, intervalMs) {
  const tick = () => { if (!document.hidden) refresh() }
  const timer = setInterval(tick, intervalMs)
  document.addEventListener('visibilitychange', tick)
  return () => {
    clearInterval(timer)
    document.removeEventListener('visibilitychange', tick)
  }
}
