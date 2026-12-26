import { normalizeBatchResults, batchIssues, validPreview } from '../utils/responseContracts'
import { computed, ref } from 'vue'
import { storeToRefs } from 'pinia'

import { BATCH_MAX, apiErrorText, applyWifiBatch, previewWifiBatch } from '../api/endpoints'
import { useDevicesStore } from '../stores'
import { registerSessionReset } from '../utils/sessionReset'
import { useNotice } from './useNotice'

// 批量 WiFi：preview 快照绑定（preview_id 回传、确认集=执行集）。
// 表单（ssid/pwd）或选择集变更后旧预览失效，必须重新预览；
// 密码不 trim（首尾空格是密码的一部分，F5）。部分失败保留弹窗与逐台明细。
const showWifiModal = ref(false)
const wifiSsid = ref('')
const wifiPwd = ref('')
const wifiPreviewResults = ref([])
const wifiApplyResults = ref([])
const wifiBusy = ref(false)

// 预览快照：{ids, ssid, pwd, previewId}，执行时原样回传，不读当前表单。
const _snapshot = ref(null)
let _previewSeq = 0

// P1-14 会话失效/登出统一清理：WiFi 密码（含预览快照里的 pwd）、
// SSID、预览/执行结果全部清并关弹窗；在途预览响应作废。
export function resetWifiSession() {
  _previewSeq++
  showWifiModal.value = false
  wifiSsid.value = ''
  wifiPwd.value = ''
  wifiPreviewResults.value = []
  wifiApplyResults.value = []
  wifiBusy.value = false
  _snapshot.value = null
}
registerSessionReset(resetWifiSession)

export function useWifi() {
  const { setNotice } = useNotice()
  const devicesStore = useDevicesStore()
  const { selectedIds, selectedCount, selectedInstances } = storeToRefs(devicesStore)

  const wifiPreviewStale = computed(() => {
    const snap = _snapshot.value
    if (!snap) return false
    if (wifiSsid.value !== snap.ssid) return true
    if (wifiPwd.value !== snap.pwd) return true
    const current = [...selectedIds.value].sort((a, b) => a - b)
    const confirmed = [...snap.ids].sort((a, b) => a - b)
    return current.length !== confirmed.length || current.some((id, i) => id !== confirmed[i] || selectedInstances.value[id] !== snap.instances[id])
  })

  const wifiCanApply = computed(
    () => Boolean(_snapshot.value && _snapshot.value.previewId) && !wifiPreviewStale.value && !wifiBusy.value
  )

  function _validateForm() {
    const ssid = wifiSsid.value
    if (!ssid) {
      setNotice('请输入SSID', 'err')
      return null
    }
    if (new TextEncoder().encode(ssid).length > 32) {
      setNotice('SSID 不得超过 32 字节', 'err')
      return null
    }
    const pwd = wifiPwd.value // 不 trim
    if (pwd && (pwd.length < 8 || pwd.length > 63)) {
      setNotice('WiFi 密码长度必须为 8-63 位（开放网络留空）', 'err')
      return null
    }
    if (!selectedCount.value) {
      setNotice('请先勾选设备', 'err')
      return null
    }
    if (selectedCount.value > BATCH_MAX) {
      setNotice(`单次批量操作最多 ${BATCH_MAX} 台，当前选择 ${selectedCount.value} 台`, 'err')
      return null
    }
    const ids = [...selectedIds.value]
    const instances = Object.fromEntries(ids.map(id => [id, selectedInstances.value[id]]))
    if (ids.some(id => !instances[id])) {
      setNotice('设备身份缺失，请重新选择', 'warn')
      return null
    }
    return { ids, instances, ssid, pwd }
  }

  function openWifiModal() {
    if (!selectedCount.value) {
      setNotice('请先勾选设备', 'err')
      return
    }
    if (selectedCount.value > BATCH_MAX) {
      setNotice(`单次批量操作最多 ${BATCH_MAX} 台，当前选择 ${selectedCount.value} 台`, 'err')
      return
    }
    wifiApplyResults.value = []
    showWifiModal.value = true
  }

  function closeWifiModal() {
    if (wifiBusy.value) return
    showWifiModal.value = false
    wifiSsid.value = ''
    wifiPwd.value = ''
    wifiPreviewResults.value = []
    wifiApplyResults.value = []
    _snapshot.value = null
    _previewSeq++
  }

  async function previewWifi() {
    if (wifiBusy.value) return
    const form = _validateForm()
    if (!form) return
    const seq = ++_previewSeq
    wifiBusy.value = true
    try {
      const response = await previewWifiBatch({
        device_ids: form.ids,
        ssid: form.ssid,
        pwd: form.pwd,
        expected_instances: form.instances
      })
      if (seq !== _previewSeq) return
      const data = (response && response.data) || {}
      const preview = normalizeBatchResults(form.ids, data, 'wifiPreview')
      if (!validPreview(form.ids, data, preview) || preview.some(r => r.ok && r.new_wifi !== form.ssid)) {
        _snapshot.value = null
        wifiPreviewResults.value = []
        setNotice('预览结果不完整或目标不符，请重新预览', 'err')
        return
      }
      _snapshot.value = { ...form, previewId: data.preview_id }
      wifiPreviewResults.value = preview
      wifiApplyResults.value = []
      const missing = wifiPreviewResults.value.filter(r => !r.ok).length
      setNotice(
        `预览完成：共 ${wifiPreviewResults.value.length} 台设备${missing ? `，其中 ${missing} 台不存在/不可用` : ''}，确认无误后执行`,
        missing ? 'warn' : 'ok'
      )
    } catch (e) {
      if (seq !== _previewSeq) return
      _snapshot.value = null
      wifiPreviewResults.value = []
      setNotice(apiErrorText(e, '预览失败'), 'err')
    } finally {
      if (seq === _previewSeq) wifiBusy.value = false
    }
  }

  async function applyWifi() {
    if (wifiBusy.value) return
    const snap = _snapshot.value
    if (!snap || !snap.previewId) {
      setNotice('请先预览确认后再执行', 'warn')
      return
    }
    if (wifiPreviewStale.value) {
      setNotice('表单或选择已变更，预览已失效，请重新预览', 'warn')
      return
    }
    const seq = ++_previewSeq
    wifiBusy.value = true
    try {
      // 执行集 = 预览确认集快照，原样回传 preview_id。
      const response = await applyWifiBatch({
        device_ids: [...snap.ids],
        ssid: snap.ssid,
        pwd: snap.pwd,
        preview_id: snap.previewId
      })
      if (seq !== _previewSeq) return
      const data = (response && response.data) || {}
      const list = normalizeBatchResults(snap.ids, data, 'wifi', snap.ssid)
      wifiApplyResults.value = list
      // preview_id 单次使用：无论成败都作废，重试必须重新预览。
      _snapshot.value = null
      const okCount = list.filter(item => item.ok).length
      if (list.length && okCount === list.length) {
        setNotice(`WiFi 配置完成：${okCount}/${list.length} 台设备已受理且回读存在该 SSID，密码生效尚未验证`, 'ok')
        wifiBusy.value = false
        closeWifiModal()
        await devicesStore.refresh()
      } else {
        // 部分/全部失败：保留弹窗与逐台明细，不假成功、不清表单。
        setNotice(
          `WiFi 配置完成：${okCount}/${list.length} 台成功，${batchIssues(list)}，明细见弹窗（重试需重新预览）`,
          okCount ? 'warn' : 'err'
        )
        await devicesStore.refresh()
      }
    } catch (e) {
      if (seq !== _previewSeq) return
      // 整批被拒（preview_id 失效/不一致等）：保留表单与预览结果，
      // 但 preview_id 可能已被消费，作废快照要求重新预览。
      _snapshot.value = null
      setNotice(apiErrorText(e, 'WiFi 配置失败'), 'err')
    } finally {
      if (seq === _previewSeq) wifiBusy.value = false
    }
  }

  return {
    showWifiModal,
    wifiSsid,
    wifiPwd,
    wifiPreviewResults,
    wifiApplyResults,
    wifiBusy,
    wifiCanApply,
    wifiPreviewStale,
    openWifiModal,
    closeWifiModal,
    previewWifi,
    applyWifi
  }
}
