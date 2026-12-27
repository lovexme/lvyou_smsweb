// API values are Unix seconds. datetime-local represents browser wall time.
const pad = n => String(n).padStart(2, '0')

export function formatTs(seconds) {
  const n = Number(seconds)
  if (!Number.isSafeInteger(n) || n <= 0) return '-'
  const d = new Date(n * 1000)
  if (!Number.isFinite(d.getTime())) return '-'
  return [d.getFullYear(), pad(d.getMonth() + 1), pad(d.getDate())].join('-') +
    ' ' + [d.getHours(), d.getMinutes(), d.getSeconds()].map(pad).join(':')
}

export function localMinute(value, end = false) {
  if (!value) return ''
  const d = new Date(value)
  const seconds = d.getTime() / 1000
  // JS normalizes nonexistent dates and DST gaps. Reject instead of shifting.
  if (!Number.isSafeInteger(seconds) || seconds < 0 ||
      !/^\d{4}-\d\d-\d\dT\d\d:\d\d$/.test(value) ||
      d.getFullYear() !== Number(value.slice(0, 4)) ||
      [d.getMonth() + 1, d.getDate(), d.getHours(), d.getMinutes()].some(
        (part, i) => part !== Number(value.slice(5 + i * 3, 7 + i * 3)))) {
    throw new Error('请选择有效的本地日期和时间')
  }
  return seconds + (end ? 59 : 0)
}
