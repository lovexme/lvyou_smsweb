import { ref } from 'vue'
import { canUpgrade, checkedRows, isPending, mergeUpgradeResults } from '../utils/ota555'
import { storeToRefs } from 'pinia'

import { BATCH_MAX, apiErrorText, checkOtaBatch, upgradeOtaBatch } from '../api/endpoints'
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
const otaTargetLabel = ref('')
let _checkSeq = 0

// P1-14 会话失效/登出统一清理：OTA 结果/阶段/检查快照清并关
// 弹窗；在途检查响应作废。
export function resetOtaSession() {
  otaTargetLabel.value = ''
  _checkSeq++
  showOtaModal.value = false
  otaResults.value = []
  otaUpgrading.value = false
  otaChecking.value = false
  otaPhase.value = 'idle'
  otaPhaseText.value = ''
  otaUpgradeLaunched.value = false
  _checkIds.value = []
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
  const { selectedIds, selectedCount } = storeToRefs(devicesStore)

  function openOtaSingle(device) {
    if (showOtaModal.value || otaChecking.value || otaUpgrading.value || device?.status !== 'online' ||
        !Number.isSafeInteger(device.id) || device.id < 1) return
    resetOtaSession()
    _checkIds.value = [device.id]
    otaTargetLabel.value = [device.alias, device.ip, '#' + device.id].filter(Boolean).join(' · ')
    showOtaModal.value = true
  }

  function openOtaModal() {
    if (showOtaModal.value || otaChecking.value || otaUpgrading.value) return
    otaTargetLabel.value = ''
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
    otaUpgradeLaunched.value = false
    _setPhase('idle')
    showOtaModal.value = true
  }

  function closeOtaModal() {
    if (otaChecking.value || otaUpgrading.value) return
    showOtaModal.value = false
    otaResults.value = []
    _checkIds.value = []
    otaUpgradeLaunched.value = false
    _setPhase('idle')
    _checkSeq++
  }

  async function checkOta() {
    if (otaChecking.value || otaUpgrading.value) return
    const ids = _checkIds.value.length ? [..._checkIds.value] : [...selectedIds.value]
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
      const response = await checkOtaBatch(ids)
      if (seq !== _checkSeq) return
      const data = (response && response.data) || {}
      _checkIds.value = ids
      otaResults.value = checkedRows(ids, Array.isArray(data.results) ? data.results : [])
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

  async function upgradeOta() {
    if (otaChecking.value || otaUpgrading.value) return
    // 已升级确认/结果未确认的台不重复下发；升级后回读检查若仍显示
    // 可升级（新检查结果无 pending/upgraded 状态）才可再次升级。
    const targets = otaResults.value.filter(r => _checkIds.value.includes(r.id) && canUpgrade(r))
    if (!targets.length) {
      setNotice('没有可升级的设备，请先检查版本', 'warn')
      return
    }
    const targetIds = targets.map(r => r.id)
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
    if (!ok || seq !== _checkSeq || !showOtaModal.value || otaChecking.value || otaUpgrading.value) return
    otaUpgrading.value = true
    // 记录是否实际发起：请求发出即置 true；被 4xx 明确拒绝时改回
    // false（未下发到设备）；超时/断网/5xx 保持 true（结果未确认）。
    otaUpgradeLaunched.value = true
    _setPhase('upgrading')
    try {
      // 执行集与确认集一致：只发 targetIds。
      const response = await upgradeOtaBatch(targetIds, versions)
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
      setNotice(
        'OTA 升级结果：' + parts.join('；'),
        pending || skipped || failed ? 'warn' : 'ok'
      )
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
    openOtaSingle,
    otaTargetLabel,
    openOtaModal,
    closeOtaModal,
    checkOta,
    upgradeOta
  }
}
