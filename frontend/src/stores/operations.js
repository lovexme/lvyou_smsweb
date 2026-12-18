import { defineStore } from 'pinia'
import { ref } from 'vue'
import { api } from '../api/client'
import { useNoticeStore } from './notice'

// One poller per application. Only the operations page requests trend data.
export const useOperationsStore = defineStore('operations', () => {
  const report = ref(null), busy = ref(false), error = ref(''), deviceId = ref(0)
  const notice = ref(''), notify = ref(false), notifyHelp = ref(''), prompting = ref(false)
  const toast = useNoticeStore()
  let previous = new Map()
  let account = null, detailed = false, request = null, session = 0, notification

  function remember(enabled) {
    notify.value = enabled
    try {
      const key = 'lvyou.device-alerts.' + account
      if (enabled) localStorage.setItem(key, '1')
      else localStorage.removeItem(key)
    } catch {
      notifyHelp.value = '无法保存偏好，本次设置仅在当前页面有效。'
    }
  }

  async function toggleNotify() {
    if (account === null || prompting.value) return
    notifyHelp.value = ''
    if (notify.value) {
      remember(false)
      notification?.close()
      return
    }
    const before = session
    prompting.value = true
    try {
      if (!window.isSecureContext || !window.Notification) throw Error()
      const permission = await Notification.requestPermission()
      if (before !== session) return
      if (permission === 'granted') remember(true)
      else notifyHelp.value = '未获得通知权限，继续使用站内提醒。'
    } catch {
      if (before === session) notifyHelp.value = '浏览器通知不可用，请使用支持通知的 HTTPS 页面。'
    } finally {
      if (before === session) prompting.value = false
    }
  }

  function announce(data) {
    const next = new Map()
    const changes = []
    for (const d of data.devices) {
      if (!Number.isSafeInteger(d.id) || typeof d.online !== 'boolean' || typeof d.name !== 'string') throw Error()
      const key = d.id + '/' + (d.instance_id || '')
      next.set(key, d.online)
      if (previous.has(key) && previous.get(key) !== d.online) changes.push(d)
    }
    previous = next
    if (!changes.length) return
    const body = changes.slice(0, 3).map(d => d.name + ' #' + d.id + (d.online ? ' 恢复在线' : ' 离线')).join('、')
      + (changes.length > 3 ? ' 等 ' + changes.length + ' 台设备状态变化' : '')
    notice.value = new Date(data.ts * 1000).toLocaleString('zh-CN', { hour12: false }) + ' · ' + body
    if (!detailed && !toast.text && !document.hidden) toast.set(body, 'info')
    if (notify.value) {
      try { notification = new Notification('设备状态变化', { body, tag: 'ops-device-change' }) }
      catch {
        remember(false)
        notifyHelp.value = '浏览器通知失败，继续使用站内提醒。'
      }
    }
  }

  function cancel() {
    request?.abort()
    request = null
    busy.value = false
  }
  function reset() {
    session++
    cancel()
    account = null
    detailed = prompting.value = notify.value = false
    previous.clear()
    report.value = null
    deviceId.value = 0
    notice.value = error.value = notifyHelp.value = ''
    notification?.close()
    notification = null
  }

  async function load() {
    if (account === null || request) return
    const controller = new AbortController()
    request = controller
    busy.value = true
    const detailParams = deviceId.value === -1 ? { archived: true } : (deviceId.value ? { device_id: deviceId.value } : {})
    const params = detailed ? detailParams : { status_only: true }
    try {
      const { data } = await api.get('/api/operations', { params, signal: controller.signal })
      if (request !== controller) return
      if (!data.ok || !Array.isArray(data.devices) || !Number.isFinite(data.ts)) throw Error()
      if (detailed && !['days', 'warnings', 'history'].every(k => Array.isArray(data[k]))) throw Error()
      announce(data)
      if (detailed) report.value = data
      error.value = ''
    } catch {
      if (request === controller) error.value = '统计加载失败。请刷新重试，已有数据保留上次结果。'
    } finally {
      if (request === controller) {
        request = null
        busy.value = false
      }
    }
  }
  function poll() {
    if (!document.hidden || notify.value) return load()
  }
  function selectDevice(id) {
    if (!detailed || id === deviceId.value) return
    deviceId.value = id
    if (report.value) report.value.history = []
    cancel()
    return load()
  }
  function activate(user, full) {
    if (user === null) return reset()
    const changed = user !== account
    if (changed) {
      reset()
      account = user
      try {
        notify.value = window.isSecureContext && window.Notification?.permission === 'granted'
          && localStorage.getItem('lvyou.device-alerts.' + account) === '1'
      } catch { notify.value = false }
    }
    if (full !== detailed) {
      cancel()
      detailed = full
      report.value = null
      deviceId.value = 0
      error.value = ''
    }
    if (changed || full) return poll()
  }
  return { report, busy, error, deviceId, notice, notify, notifyHelp, prompting, toggleNotify,
    selectDevice, load, poll, reset, activate }
})
