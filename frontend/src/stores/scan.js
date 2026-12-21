// 扫描工作流：启动 + 轮询真实计数 + 取消（阶段2 cancel 接口）。
// status: running|saving|done|cancelled|error；计数 total/probed/found/failed
// 为后端真实值，前端不自算、不冒充。启动 400（公网/IPv6/超大网段等）
// 直接展示后端 detail。
import { defineStore } from 'pinia'
import { ref } from 'vue'

import { apiErrorText, cancelScan, getScanStatus, startScan } from '../api/endpoints'
import { useDevicesStore } from './devices'
import { useNoticeStore } from './notice'
import { rememberRange, scanReasons, scanSummary } from '../utils/scanTarget'

const POLL_INTERVAL_MS = 2000
// 原版 60 次（2 分钟）后放弃轮询：大网段扫描未结束时取消按钮随之消失、
// 再点扫描又被后端 409。放宽到 300 次（10 分钟）与后端任务生命周期对齐。
const POLL_MAX_TICKS = 300

export const useScanStore = defineStore('scan', () => {
  const choosing = ref(false)
  const scanning = ref(false)
  const cancelling = ref(false)
  const scanId = ref('')
  // {status, progress, total, probed, found, failed, failure_reasons, save_failed, cidr}
  const scanStatus = ref(null)

  // 轮询代次：新扫描/取消收尾后，旧轮询响应不得覆盖当前状态。
  let _pollSeq = 0

  // Read the optional device credentials only at dispatch. Pinia gets a
  // function, never form values in its action arguments or state.
  async function start(makePayload = () => ({})) {
    if (scanning.value) return false
    const notice = useNoticeStore()
    const devicesStore = useDevicesStore()
    const seq = ++_pollSeq
    scanId.value = ''
    scanning.value = true
    cancelling.value = false
    scanStatus.value = null
    notice.set('正在提交扫描任务...', 'info')
    try {
      const payload = makePayload()
      if (!payload) return false
      const { data = {} } = await startScan(payload)
      if (seq !== _pollSeq) return false // 会话已清理，不写回/不轮询
      if (data.ok === false || !data.scanId) {
        notice.set(data.detail || data.error || '扫描任务创建失败', 'err')
        return false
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
      notice.set(
        `扫描进行中${data.cidr ? '（' + data.cidr + '）' : ''}，共 ${data.total || 0} 个地址...`,
        'info'
      )

      let completed = false
      let pollFailures = 0
      for (let i = 0; i < POLL_MAX_TICKS; i++) {
        await new Promise(resolve => setTimeout(resolve, POLL_INTERVAL_MS))
        if (seq !== _pollSeq) return false
        let st
        try {
          const statusResp = await getScanStatus(data.scanId)
          st = (statusResp && statusResp.data) || {}
          pollFailures = 0
        } catch (e) {
          if (seq !== _pollSeq) return false
          pollFailures++
          // 任务不存在（404）是确定性失败，不无限轮询冒充进行中。
          if (e && e.response && e.response.status === 404) {
            completed = true
            notice.set(apiErrorText(e, '扫描任务不存在'), 'err')
            break
          }
          if (pollFailures >= 5) {
            completed = true
            notice.set('扫描状态查询连续失败，结果未确认，可稍后刷新设备列表核对', 'warn')
            break
          }
          continue
        }
        if (seq !== _pollSeq) return false
        // A poll started before the cancellation response may still say running.
        if (scanStatus.value?.status === 'saving' && st.status === 'running') continue
        scanStatus.value = st
        const reasons = scanReasons(st)
        const summary = scanSummary(st) + (reasons ? '。' + reasons : '')
        if (st.status === 'done') {
          completed = true
          const credentialIssue = st.failure_reasons?.auth_failed > 0
          const hint = credentialIssue
            ? '。可填写单台设备 IP，在高级设置中核对设备账号和密码。'
            : st.found === 0 ? '。请核对网段和设备端口，网络信息见「设置 → 关于」。' : ''
          notice.set('扫描完成，' + summary + hint, st.found && !st.save_failed && !credentialIssue ? 'ok' : 'warn')
          await devicesStore.refresh()
          break
        } else if (st.status === 'cancelled') {
          completed = true
          notice.set('扫描已取消，' + summary, 'warn')
          await devicesStore.refresh()
          break
        } else if (st.status === 'error') {
          completed = true
          notice.set((st.progress || '扫描出错') + '。' + summary, 'err')
          await devicesStore.refresh()
          break
        } else {
          const action = st.status === 'saving' ? '正在保存已发现设备' : '扫描中'
          notice.set(action + '，' + scanSummary(st), 'info')
        }
      }
      if (!completed) {
        notice.set('扫描轮询超时，结果未确认，设备可能稍后出现，可刷新确认', 'warn')
        await devicesStore.refresh()
      }
      return true
    } catch (e) {
      if (seq === _pollSeq) {
        // 400 文案（网段不合法等）/409 已有任务/429 限流原样展示。
        notice.set(apiErrorText(e, '扫描启动失败，请检查网络连接'), 'err')
      }
      return false
    } finally {
      if (seq === _pollSeq) {
        scanning.value = false
        cancelling.value = false
      }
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
      if (data.ok === false) {
        notice.set(data.detail || data.error || '取消扫描失败', 'err')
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

  return { choosing, scanning, cancelling, scanId, scanStatus, start, cancel, reset }
})
