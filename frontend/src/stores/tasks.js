import { registerSessionReset } from '../utils/sessionReset.js'

// 只允许明确列出的批量写操作。请求与响应不进入任务列表，设备编号仅取正整数。
const labels = new Map(Object.entries({
  'delete': '删除设备',
  wifi: 'WiFi 配置',
  sim: 'SIM 配置',
  forward: '基础转发',
  'enhanced-forward': '增强转发',
  'config/write': '配置写入',
  'config/preset/write': '预设写入',
  'ota/upgrade': 'OTA 升级',
  restart: '整机重启',
  'slot-restart': '卡槽重启'
}))

function classify(row) {
  if (!row) return 'unknown'
  if (row.status === 'latest') return 'latest'
  if (row.status === 'accepted') return 'accepted'
  if (row.pending || row.unconfirmed || ['unknown','pending','unconfirmed'].includes(row.status)) return 'unknown'
  if (row.ok === false || ['failed','error'].includes(row.status)) return 'failed'
  return row.ok === true ? 'success' : 'unknown'
}

export function createHistory() {
  let tasks = []
  let serial = 0
  const listeners = new Set()
  function publish(next) {
    let finished = 0
    tasks = next.filter(t => !t.done || ++finished <= 30)
    for (const notify of listeners) notify(tasks)
  }
  function start(config) {
    const { method, url, data } = config
    if (method?.toLowerCase() !== 'post') return
    if (url === '/api/login' || url === '/api/logout') {
      publish([])
      return
    }
    const prefix = '/api/devices/batch/'
    if (!url?.startsWith(prefix)) return
    const label = labels.get(url.slice(prefix.length))
    if (!label || !Array.isArray(data?.device_ids)) return
    const ids = [...new Set(data.device_ids.filter(n => Number.isSafeInteger(n) && n > 0))]
    if (!ids.length) return
    const key = ++serial
    publish([{ key, label, start: Date.now(), done: false, devices: ids.map(id => ({ id, status: 'running' })) }, ...tasks])
    return key
  }
  function finish(key, response) {
    if (!key || !tasks.some(t => t.key === key && !t.done)) return
    const rows = new Map()
    if (Array.isArray(response?.data?.results)) {
      for (const row of response.data.results) {
        if (row) rows.set(row.id, rows.has(row.id) ? 'unknown' : classify(row))
      }
    }
    const fallback = [400,403,404,409,422,429].includes(response?.status) ? 'failed' : 'unknown'
    publish(tasks.map(t => {
      if (t.key !== key) return t
      const counts = { success: 0, failed: 0, unknown: 0, latest: 0 }
      const devices = t.devices.map(({ id }) => {
        const status = rows.get(id) || fallback
        counts[status === 'accepted' ? 'unknown' : status]++
        return { id, status }
      })
      return { ...t, done: true, end: Date.now(), devices, counts }
    }))
  }
  return {
    start, finish,
    reset: () => publish([]),
    clearFinished: () => publish(tasks.filter(t => !t.done)),
    subscribe(fn) {
      listeners.add(fn)
      fn(tasks)
      return () => listeners.delete(fn)
    }
  }
}

export const taskHistory = createHistory()
registerSessionReset(taskHistory.reset)

export function trackBatches(client) {
  // WeakMap 不保留 Axios 配置对象。清理后旧请求返回不会重建任务。
  const active = new WeakMap()
  client.interceptors.request.use(config => {
    const key = taskHistory.start(config)
    if (key) active.set(config, key)
    return config
  }, error => { throw error }, { synchronous: true })
  client.interceptors.response.use(response => {
    taskHistory.finish(active.get(response.config), response)
    return response
  }, error => {
    taskHistory.finish(active.get(error?.config), error?.response)
    return Promise.reject(error)
  })
}

// Server history stores enum values only. Derive translated text and counts at display time.
export function savedTask(row) {
  const counts = { success: 0, failed: 0, unknown: 0, latest: 0 }
  const devices = row.devices.map(device => {
    if (!row.done) return { id: device.id, status: 'running' }
    const status = device.status
    counts[Object.hasOwn(counts, status) ? status : 'unknown']++
    return device
  })
  return { ...row, devices, counts, label: labels.get(row.kind) || '批量操作' }
}
