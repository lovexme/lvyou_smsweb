// 扫描工作流：启动 + 轮询真实计数 + 取消（阶段2 cancel 接口）。
// status: running|saving|done|cancelled|error；计数 total/probed/found/failed
// 为后端真实值，前端不自算、不冒充。启动 400（公网/IPv6/超大网段等）
// 直接展示后端 detail。
import { defineStore } from 'pinia'
import { ref } from 'vue'

import { apiErrorText, cancelScan, getActiveScan, getScanStatus, startScan } from '../api/endpoints'
import { useDevicesStore } from './devices'
import { useNoticeStore } from './notice'
import { rememberRange, scanReasons, scanSummary } from '../utils/scanTarget'

const POLL_INTERVAL_MS = 2000
// Poll slowly while disconnected; server controls the actual job deadline.
const RETRY_INTERVAL_MS = 10000

export const useScanStore = defineStore('scan', () => {
  const choosing = ref(false)
  const scanning = ref(false)
  const cancelling = ref(false)
  const scanId = ref('')
  // {status, progress, total, probed, found, failed, failure_reasons, save_failed, cidr}
  const scanStatus = ref(null)

  // 轮询代次：新扫描/取消收尾后，旧轮询响应不得覆盖当前状态。
  let _pollSeq = 0

  function finish(seq) {
    if (seq === _pollSeq) {
      scanning.value = false
      cancelling.value = false
    }
  }

  async function poll(seq, id) {
    const notice = useNoticeStore()
    const devicesStore = useDevicesStore()
    let failures = 0
    try {
      while (seq === _pollSeq) {
        await new Promise(resolve => setTimeout(resolve, failures >= 5 ? RETRY_INTERVAL_MS : POLL_INTERVAL_MS))
        if (seq !== _pollSeq) return false
        let st
        try {
          st = (await getScanStatus(id))?.data
          if (!st || st.scanId !== id || !['running','saving','done','cancelled','error'].includes(st.status)) {
            throw new Error('扫描状态响应格式错误')
          }
          failures = 0
        } catch (e) {
          if (seq !== _pollSeq) return false
          if (e?.response?.status === 404) {
            notice.set(apiErrorText(e, '扫描任务不存在'), 'err')
            return false
          }
          if (e?.response?.status === 401) return false
          failures++
          // Keep the active ID and cancellation controls; reconnect without
          // reporting completion after a temporary network outage.
          if (failures === 5) notice.set('扫描状态暂无法确认，正在自动重连；可尝试取消任务。', 'warn')
          continue
        }
        if (seq !== _pollSeq) return false
        if (scanStatus.value?.status === 'saving' && st.status === 'running') continue
        scanStatus.value = st
        const reasons = scanReasons(st)
        const summary = scanSummary(st) + (reasons ? '。' + reasons : '')
        if (st.status === 'done') {
          const credentialIssue = st.failure_reasons?.auth_failed > 0
          const hint = credentialIssue
            ? '。可填写单台设备 IP，在高级设置中核对设备账号和密码。'
            : st.found === 0 ? '。请核对网段和设备端口，网络信息见「设置 → 关于」。' : ''
          notice.set('扫描完成，' + summary + hint, st.found && !st.save_failed && !credentialIssue ? 'ok' : 'warn')
          await devicesStore.refresh()
          return true
        } else if (st.status === 'cancelled') {
          notice.set('扫描已取消，' + summary, 'warn')
          await devicesStore.refresh()
          return true
        } else if (st.status === 'error') {
          notice.set((st.progress || '扫描出错') + '。' + summary, 'err')
          await devicesStore.refresh()
          return false
        } else {
          const action = st.status === 'saving' ? '正在保存已发现设备' : '扫描中'
          notice.set(action + '，' + scanSummary(st), 'info')
        }
      }
      return false
    } finally {
      finish(seq)
    }
  }

  // Restore the active server job after a reload/relogin. No device
  // credentials or job IDs need to be persisted in browser storage.
  async function restore() {
    if (scanning.value) return false
    const seq = ++_pollSeq
    scanning.value = true
    try {
      const data = (await getActiveScan())?.data
      if (seq !== _pollSeq) return false
      const job = data?.job
      if (data?.ok !== true || !job?.scanId || !['running','saving'].includes(job.status)) {
        finish(seq)
        return false
      }
      choosing.value = false
      scanId.value = job.scanId
      scanStatus.value = job
      cancelling.value = false
      rememberRange(job.cidr)
      void poll(seq, job.scanId)
      return true
    } catch {
      finish(seq)
      return false
    }
  }

  // Read the optional device credentials only at dispatch. Pinia gets a
  // function, never form values in its action arguments or state.
  async function start(makePayload = () => ({})) {
    if (scanning.value) return false
    const notice = useNoticeStore()
    const seq = ++_pollSeq
    scanId.value = ''
    scanning.value = true
    cancelling.value = false
    scanStatus.value = null
    notice.set('正在提交扫描任务...', 'info')
    let handedOff = false
    try {
      const payload = makePayload()
      if (!payload) return false
      const { data = {} } = await startScan(payload)
      if (seq !== _pollSeq) return false
      if (data.ok !== true || !data.scanId) {
        notice.set(data.detail || data.error || '扫描任务创建结果未确认', 'warn')
        // The server may have created the job despite a malformed response.
        finish(seq)
        handedOff = true
        return await restore()
      }
      rememberRange(data.cidr)
      scanId.value = data.scanId
      scanStatus.value = {
        status: 'running',
        progress: '扫描中...',
        total: data.total || 0,
        probed: 0,
        found: 0,
        failed: 0,
        cidr: data.cidr || ''
      }
      notice.set(`扫描进行中${data.cidr ? '（' + data.cidr + '）' : ''}，共 ${data.total || 0} 个地址...`, 'info')
      handedOff = true
      return await poll(seq, data.scanId)
    } catch (e) {
      if (seq !== _pollSeq) return false
      notice.set(apiErrorText(e, '扫描启动失败，请检查网络连接'), 'err')
      // A conflict or lost response can mean the job is already running.
      if (e?.response?.status === 409 || !e?.response || e?.response?.status >= 500) {
        finish(seq)
        handedOff = true
        return await restore()
      }
      return false
    } finally {
      if (!handedOff) finish(seq)
    }
  }

  // 取消只发请求，最终状态以轮询到 cancelled 为准，不提前报「已取消」。
  async function cancel() {
    const notice = useNoticeStore()
    if (!scanning.value || !scanId.value || cancelling.value || scanStatus.value?.status !== 'running') return false
    cancelling.value = true
    const seq = _pollSeq
    try {
      const resp = await cancelScan(scanId.value)
      if (seq !== _pollSeq || !scanning.value || ['done', 'error', 'cancelled'].includes(scanStatus.value?.status)) return false
      const data = (resp && resp.data) || {}
      if (data.ok !== true || data.scanId !== scanId.value) {
        notice.set(data.detail || data.error || '取消扫描结果未确认，请继续核对状态', 'warn')
        cancelling.value = false
        return false
      }
      if (data.already_finished) {
        notice.set('扫描已结束，无需取消', 'info')
      } else if (data.status === 'saving') {
        scanStatus.value = { ...scanStatus.value, status: 'saving' }
        notice.set('已进入保存阶段，不能取消；已发现设备将继续保存', 'info')
        cancelling.value = false
      } else if (data.cancel_requested) {
        notice.set('已请求取消扫描，等待任务收尾...', 'info')
      } else {
        cancelling.value = false
      }
      return true
    } catch (e) {
      if (seq !== _pollSeq) return false
      notice.set(apiErrorText(e, '取消扫描失败'), 'err')
      cancelling.value = false
      return false
    }
  }

  // P1-14 会话失效/登出：停轮询（_pollSeq++ 使在途轮询响应与
  // 后续 tick 全部作废，不再发请求/弹提示/刷列表）并清扫描状态。
  // 后端扫描任务本身不取消（无会话也可继续），重登后以列表为准。
  function reset() {
    _pollSeq++
    rememberRange(null)
    choosing.value = false
    scanning.value = false
    cancelling.value = false
    scanId.value = ''
    scanStatus.value = null
  }

  return { choosing, scanning, cancelling, scanId, scanStatus, start, cancel, restore, reset }
})
