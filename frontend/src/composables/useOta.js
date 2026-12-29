import { normalizeBatchResults } from '../utils/responseContracts'
import { ref } from 'vue'
import { canUpgrade, isPending, mergeUpgradeResults, OTA_AUTO_RECHECK_MS } from '../utils/ota555'
import { storeToRefs } from 'pinia'

import { BATCH_MAX, apiErrorText, checkOtaBatch, upgradeOtaBatch, resolveOtaPending } from '../api/endpoints'
import { useDevicesStore, useDialogStore } from '../stores'
import { isTimeoutError, otaPhaseMessage } from '../utils/v511'
import { registerSessionReset } from '../utils/sessionReset'
import { useNotice } from './useNotice'

// 批量 OTA。v5.1.1（复核 09）：检查、下发、升级后回读三阶段文案分开，
// 并记录是否实际发起升级（otaUpgradeLaunched）。只检查超时只说
// 「检查超时，未发起升级」，绝不解释为升级已触发/设备重启中。
// 另保留既有纪律：确认集=执行集（只升级 ok && hasUpdate 的台）、
// upgrade 带 confirm:true、pending/unknown 未确认不报定论、
// 部分失败保留弹窗与逐台明细。
const showOtaModal = ref(false)
const otaResults = ref([])
const otaUpgrading = ref(false)
const otaChecking = ref(false)
// idle|checking|checked|check-failed|check-timeout|rechecking|rechecked|
// recheck-failed|recheck-timeout|upgrading|upgrade-done|upgrade-unknown|
// upgrade-rejected
const otaPhase = ref('idle')
const otaPhaseText = ref('')
const otaUpgradeLaunched = ref(false)
// 检查快照设备集：升级/复查以此为准，选择集事后变更不串台。
const _checkIds = ref([])
const _checkInstances = ref({})
let _checkSeq = 0
let _autoRecheckTimer = null

function clearOtaAutoRecheck() {
  if (_autoRecheckTimer) {
    clearTimeout(_autoRecheckTimer)
    _autoRecheckTimer = null
  }
}

// P1-14 会话失效/登出统一清理：OTA 结果/阶段/检查快照清并关
// 弹窗；在途检查响应作废。
export function resetOtaSession() {
  _checkSeq++
  clearOtaAutoRecheck()
  showOtaModal.value = false
  otaResults.value = []
  otaUpgrading.value = false
  otaChecking.value = false
  otaPhase.value = 'idle'
  otaPhaseText.value = ''
  otaUpgradeLaunched.value = false
  _checkIds.value = []
  _checkInstances.value = {}
}
registerSessionReset(resetOtaSession)

function _setPhase(phase, detail = '') {
  otaPhase.value = phase
  otaPhaseText.value = otaPhaseMessage(phase, {
    launched: otaUpgradeLaunched.value,
    detail
  })
  return otaPhaseText.value
}

export function useOta() {
  const { setNotice } = useNotice()
  const devicesStore = useDevicesStore()
  const dialogStore = useDialogStore()
  const { selectedIds, selectedCount, selectedInstances } = storeToRefs(devicesStore)

  function openOtaModal() {
    clearOtaAutoRecheck()
    if (!selectedCount.value) {
      setNotice('请先勾选设备', 'err')
      return
    }
    if (selectedCount.value > BATCH_MAX) {
      setNotice(`单次 OTA 批量最多 ${BATCH_MAX} 台，当前选择 ${selectedCount.value} 台`, 'err')
      return
    }
    otaResults.value = []
    _checkIds.value = [...selectedIds.value]
    _checkInstances.value = { ...selectedInstances.value }
    otaUpgradeLaunched.value = false
    _setPhase('idle')
    showOtaModal.value = true
  }

  function closeOtaModal() {
    if (otaChecking.value || otaUpgrading.value) return
    clearOtaAutoRecheck()
    showOtaModal.value = false
    otaResults.value = []
    _checkIds.value = []
    _checkInstances.value = {}
    otaUpgradeLaunched.value = false
    _setPhase('idle')
    _checkSeq++
  }

  // 升级后自动复查：30 秒后若弹窗仍开着且没有进行中的检查/升级，自动回读版本。
  function scheduleOtaAutoRecheck() {
    clearOtaAutoRecheck()
    _autoRecheckTimer = setTimeout(() => {
      _autoRecheckTimer = null
      if (!showOtaModal.value || otaChecking.value || otaUpgrading.value) return
      checkOta()
    }, OTA_AUTO_RECHECK_MS)
  }

  async function checkOta() {
    if (otaChecking.value || otaUpgrading.value) return
    clearOtaAutoRecheck()
    const ids = [..._checkIds.value]
    if (!ids.length) {
      setNotice('请先勾选设备', 'err')
      return
    }
    if (ids.length > BATCH_MAX) {
      setNotice(`单次 OTA 批量最多 ${BATCH_MAX} 台，当前选择 ${ids.length} 台`, 'err')
      return
    }
    // 已实际下发过升级后的检查是「升级后回读」，与首次检查分开表述。
    const isRecheck = otaUpgradeLaunched.value
    const seq = ++_checkSeq
    otaResults.value = []
    otaChecking.value = true
    _setPhase(isRecheck ? 'rechecking' : 'checking')
    try {
      const instances = Object.fromEntries(ids.map(id => [id, _checkInstances.value[id]]))
      if (ids.some(id => !instances[id])) throw new Error('设备身份缺失，请重新选择')
      const response = await checkOtaBatch(ids, instances)
      if (seq !== _checkSeq) return
      const data = (response && response.data) || {}
      _checkIds.value = ids
      otaResults.value = normalizeBatchResults(ids, data, 'otaCheck')
      _setPhase(isRecheck ? 'rechecked' : 'checked')
      const updatable = otaResults.value.filter(canUpgrade).length
      const failed = otaResults.value.filter(r => !r.ok).length
      setNotice(
        isRecheck
          ? `升级后回读检查完成：${updatable} 台仍显示可升级，${failed} 台检查失败/未确认`
          : `OTA 检查完成（尚未发起升级）：${updatable} 台可升级，${failed} 台检查失败/未确认`,
        failed ? 'warn' : 'info'
      )
    } catch (e) {
      if (seq !== _checkSeq) return
      // 检查阶段失败/超时：未下发升级请求，文案不得提设备重启。
      const timeout = isTimeoutError(e)
      const phase = isRecheck
        ? timeout
          ? 'recheck-timeout'
          : 'recheck-failed'
        : timeout
          ? 'check-timeout'
          : 'check-failed'
      const text = _setPhase(phase, timeout ? '' : apiErrorText(e, 'OTA 检查失败'))
      setNotice(text, 'err')
    } finally {
      if (seq === _checkSeq) otaChecking.value = false
    }
  }

  async function resolvePending(r) {
    if (otaChecking.value || otaUpgrading.value || !r.pending_claim || !r.instance_id || !r.currentVer || !r.newVer) return
    const seq = _checkSeq
    const ok = await dialogStore.confirm({
      title: '确认解除升级保护',
      message: `请先通过设备本身确认 #${r.id} 已停止升级且版本仍为 ${r.currentVer}。仅解除此前升级占位，不会立即下发升级。若设备仍在升级，解除保护后重新升级可能损坏固件。`,
      confirmText: '我已核实，解除保护',
      danger: true
    })
    if (!ok || seq !== _checkSeq || otaChecking.value || otaUpgrading.value) return
    otaChecking.value = true
    try {
      const response = await resolveOtaPending({
        deviceId: r.id, expected_instance_id: r.instance_id,
        expected_current: r.currentVer, expected_candidate: r.newVer, pending_claim: r.pending_claim
      })
      if (seq !== _checkSeq) return
      if (response?.data?.ok !== true) throw new Error('解除保护结果未确认')
      // Require a fresh read and new explicit confirmation before sending any command.
      otaResults.value = []
      setNotice('已解除保护，需重新检查版本后确认升级。', 'warn')
    } catch (e) {
      if (seq === _checkSeq) setNotice(apiErrorText(e, '无法解除升级保护，请重新检查'), 'err')
    } finally {
      if (seq === _checkSeq) otaChecking.value = false
    }
  }

  async function upgradeOta() {
    if (otaChecking.value || otaUpgrading.value) return
    clearOtaAutoRecheck()
    // 已升级确认/结果未确认的台不重复下发；升级后回读检查若仍显示
    // 可升级（新检查结果无 pending/upgraded 状态）才可再次升级。
    const targets = otaResults.value.filter(canUpgrade)
    if (!targets.length) {
      setNotice('没有可升级的设备，请先检查版本', 'warn')
      return
    }
    const targetIds = targets.map(r => r.id)
    if (targets.some(r => !r.instance_id)) {
      setNotice('缺少设备身份，请重新检查版本后升级。', 'warn')
      return
    }
    const instances = Object.fromEntries(targets.map(r => [r.id, r.instance_id]))
    const versions = Object.fromEntries(targets.map(r => [r.id, r.newVer]))
    const seq = _checkSeq
    const ok = await dialogStore.confirm({
      title: '确认 OTA 升级',
      message:
        `确定要升级 ${targetIds.length} 台设备吗？设备会重启，升级期间将离线。\n` +
        `仅升级已确认有新版本的 ${targetIds.length} 台，其余设备不受影响。`,
      confirmText: '升级',
      danger: true
    })
    if (!ok || seq !== _checkSeq || otaUpgrading.value || otaChecking.value) return
    otaUpgrading.value = true
    // 记录是否实际发起：请求发出即置 true；被 4xx 明确拒绝时改回
    // false（未下发到设备）；超时/断网/5xx 保持 true（结果未确认）。
    otaUpgradeLaunched.value = true
    _setPhase('upgrading')
    try {
      // 执行集与确认集一致：只发 targetIds。
      const response = await upgradeOtaBatch(targetIds, versions, instances)
      if (seq !== _checkSeq) return
      const data = (response && response.data) || {}
      otaResults.value = mergeUpgradeResults(otaResults.value, targetIds,
        Array.isArray(data.results) ? data.results : [])
      const results = otaResults.value.filter(r => targetIds.includes(r.id))
      otaUpgradeLaunched.value = results.some(r => r.upgrade_triggered || r.upgrade_may_have_triggered ||
        r.status === 'upgraded' || (isPending(r) && r.upgrade_status !== 'not_started'))
      _setPhase('upgrade-done')
      const upgraded = results.filter(r => r.ok && r.status === 'upgraded').length
      const skipped = results.filter(r => isPending(r) && r.upgrade_status === 'not_started').length
      const pending = results.filter(isPending).length - skipped
      const latest = results.filter(r => r.status === 'latest').length
      const failed = results.filter(
        r => !r.ok && !isPending(r) && r.status !== 'latest'
      ).length
      const parts = [`${upgraded} 台已升级并回读确认`]
      if (skipped) parts.push(`${skipped} 台预检未确认，未触发升级`)
      if (pending) parts.push(`${pending} 台升级结果未确认，请稍后重新检查版本，勿重复升级`)
      if (latest) parts.push(`${latest} 台已是最新`)
      if (failed) parts.push(`${failed} 台失败`)
      // 升级后有「已升级确认」或「结果未确认」的台，延迟自动复查版本（仍可手动点重新检查）。
      const willRecheck = results.some(r => (r.ok && r.status === 'upgraded') || isPending(r))
      setNotice(
        'OTA 升级结果：' + parts.join('；') +
          (willRecheck ? `；${Math.round(OTA_AUTO_RECHECK_MS / 1000)} 秒后自动复查版本` : ''),
        pending || skipped || failed ? 'warn' : 'ok'
      )
      if (willRecheck) scheduleOtaAutoRecheck()
      await devicesStore.refresh().catch(() => {})
    } catch (e) {
      if (seq !== _checkSeq) return
      const status = e && e.response && e.response.status
      if ([400, 401, 403, 404, 409, 422, 429].includes(status)) {
        // 明确拒绝：升级未下发到设备，保留检查结果可修正后重试。
        otaUpgradeLaunched.value = false
        setNotice(_setPhase('upgrade-rejected', apiErrorText(e, 'OTA 升级被拒绝')), 'err')
      } else {
        // 超时/断网/5xx：请求已发出，是否被受理未确认，勿重复升级。
        otaResults.value = mergeUpgradeResults(otaResults.value, targetIds, [])
        setNotice(_setPhase('upgrade-unknown', apiErrorText(e, 'OTA 升级结果未确认')), 'warn')
      }
    } finally {
      if (seq === _checkSeq) otaUpgrading.value = false
    }
  }

  return {
    showOtaModal,
    otaResults,
    otaUpgrading,
    otaChecking,
    otaPhase,
    otaPhaseText,
    otaUpgradeLaunched,
    openOtaModal,
    closeOtaModal,
    checkOta,
    resolvePending,
    upgradeOta
  }
}
