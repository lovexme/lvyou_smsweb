import { normalizeBatchResults, batchIssues } from '../utils/responseContracts'
import { computed, ref } from 'vue'
import { storeToRefs } from 'pinia'

import {
  BATCH_MAX,
  apiErrorText,
  batchForwardDevices,
  batchRestartDevices,
  batchRestartSlot,
  batchSimDevices,
  pingDevice,
  restartDevice,
  restartSlot
} from '../api/endpoints'
import { useDevicesStore, useScanStore, useDialogStore } from '../stores'
import { displayName } from '../utils/format'
import { buildSimRows, simChangePlan, groupSimChanges, simChangeSummary } from '../utils/simPerDevice'
import { countForwardResults } from '../utils/v511'
import { registerSessionReset } from '../utils/sessionReset'
import { useNotice } from './useNotice'

// 设备列表动作 + 批量重启/卡槽重启 + 批量 SIM/转发入口。
// 通用纪律：确认弹窗前快照设备集（确认集=执行集）、上限 64 提前拦截、
// 查 ok 字段、逐台 results 明细保留、部分失败不假成功、忙碌防重复提交。
const restartBusy = ref(false)
const showRestartResults = ref(false)
const restartResults = ref([])
const restartTitle = ref('')

const showSimModal = ref(false)
const freshSlots = () => [1, 2].map(() => ({ action: 'keep', number: '' }))
const simSlots = ref(freshSlots())
const simPerDevice = ref(false)
const simDeviceRows = ref([])
const simResults = ref([])
const simBusy = ref(false)
const _simIds = ref([])
let simInstances = null

const showForwardModal = ref(false)
const forwardUrlInput = ref('')
const notifyUrlInput = ref('')
const forwardResults = ref([])
const forwardBusy = ref(false)
const _forwardIds = ref([])
let forwardInstances = null

// P1-14 会话失效/登出统一清理：重启结果、SIM 输入、转发 URL
// （可能带 token）与确认集快照全部清并关弹窗。
let _sessionSeq = 0
export function resetDeviceActionsSession() {
  _sessionSeq++
  restartBusy.value = false
  showRestartResults.value = false
  restartResults.value = []
  restartTitle.value = ''
  showSimModal.value = false
  simSlots.value = freshSlots()
  simPerDevice.value = false
  simDeviceRows.value = []
  simResults.value = []
  simBusy.value = false
  _simIds.value = []; simInstances = null
  showForwardModal.value = false
  forwardUrlInput.value = ''
  notifyUrlInput.value = ''
  forwardResults.value = []
  forwardBusy.value = false
  _forwardIds.value = []
  forwardInstances = null
}
registerSessionReset(resetDeviceActionsSession)

const PHONE_RE = /^\+?[0-9]{5,15}$/

export function useDeviceActions() {
  const { setNotice } = useNotice()
  const devicesStore = useDevicesStore()
  const scanStore = useScanStore()
  const dialogStore = useDialogStore()
  const { selectedIds, selectedCount } = storeToRefs(devicesStore)

  async function refresh() {
    await devicesStore.refresh()
  }

  // 批量结果里的失败项重选：把勾选换成失败设备，用户可直接再次下发。
  function selectFailedResults(ids) {
    const count = devicesStore.selectOnly(ids)
    if (!count) {
      setNotice('失败设备已不在列表中，请刷新后再选择', 'warn')
      return 0
    }
    setNotice(`已重选 ${count} 台失败设备，可再次下发`, 'ok')
    return count
  }

  function startScanAdd() {
    if (!scanStore.scanning) scanStore.choosing = true
  }

  async function cancelScanAdd() {
    await scanStore.cancel()
  }

  function toggleSelectAll() {
    devicesStore.toggleSelectAll()
  }

  function toggleSelect(id) {
    devicesStore.toggleSelect(id)
  }

  function isSelected(id) {
    return devicesStore.isSelected(id)
  }

  async function renameDevice(device) {
    const seq = _sessionSeq
    const target = { ...device }
    const name = await dialogStore.prompt({
      title: '修改设备别名',
      label: '请输入设备别名（最多 24 字，可清空）：',
      defaultValue: device.alias || '',
      placeholder: '别名'
    })
    if (name === null || seq !== _sessionSeq) return
    if (Array.from(name.trim()).length > 24) {
      setNotice('别名最多 24 字', 'err')
      return
    }
    await devicesStore.rename(target, name)
  }

  // groupOverride 供拖拽分组（DeviceGrid drop）直接传目标分组；
  // 无 override 时弹输入框（原版行为）。
  async function setGroup(device, groupOverride) {
    const seq = _sessionSeq
    const target = { ...device }
    let group = groupOverride
    if (group === undefined || group === null) {
      group = await dialogStore.prompt({
        title: '修改设备分组',
        label: '请输入分组名称（最多 64 字，清空回填 auto）：',
        defaultValue: device.grp || 'auto',
        placeholder: '分组'
      })
      if (group === null) return
    }
    if (seq !== _sessionSeq) return
    if (String(group).trim() === "all") {
      setNotice("all 为全部分组保留名称，请使用其他名称", "err")
      return
    }
    if (Array.from(String(group).trim()).length > 64) {
      setNotice('分组名最多 64 字', 'err')
      return
    }
    await devicesStore.regroup(target, group)
  }

  async function deleteDevice(device) {
    const seq = _sessionSeq
    const { id, instance_id: expected } = device
    if (!expected?.trim()) {
      setNotice('缺少设备身份，请刷新设备列表后重试。', 'warn')
      return
    }
    const ok = await dialogStore.confirm({
      title: '删除设备',
      message: `确认删除设备 ${displayName(device)}（${device.ip || ''}）？仅删除本系统记录，不影响设备本身。`,
      confirmText: '删除',
      danger: true
    })
    if (!ok || seq !== _sessionSeq) return
    if (devicesStore.devices.find(row => row.id === id)?.instance_id !== expected) {
      setNotice('设备已变化，请刷新列表后重新确认。', 'warn')
      return
    }
    await devicesStore.deleteOne(id, expected)
  }

  async function batchDeleteSelected() {
    const ids = _guardBatch('批量删除')
    if (!ids) return
    const seq = _sessionSeq
    const expected = Object.fromEntries(ids.map(id => [id, devicesStore.selectedInstances[id]]))
    if (ids.some(id => !expected[id]?.trim())) {
      setNotice('缺少设备身份，请取消选择并重新勾选设备。', 'warn')
      return
    }
    const ok = await dialogStore.confirm({
      title: '批量删除',
      message: `确认删除所选 ${ids.length} 台设备？仅删除本系统记录，不影响设备本身。${targetSummary(ids)}`,
      confirmText: '删除',
      danger: true
    })
    if (!ok || seq !== _sessionSeq) return
    const changed = selectedIds.value.length !== ids.length ||
      ids.some(id => devicesStore.selectedInstances[id] !== expected[id]) ||
      devicesStore.devices.some(row => Object.hasOwn(expected, row.id) && row.instance_id !== expected[row.id])
    if (changed) {
      setNotice('设备或选择已变化，请重新勾选后确认。', 'warn')
      return
    }
    await devicesStore.batchDeleteSelected(ids, expected)
  }

  function targetSummary(ids) {
    const visible = new Set(devicesStore.devices.map(d => d.id))
    const outside = ids.filter(id => !visible.has(id)).length
    return (outside ? '其中 ' + outside + ' 台在其他页。' : '') + '设备编号 ' + ids.join('、')
  }

  function _guardBatch(label) {
    const ids = [...selectedIds.value]
    if (!ids.length) {
      setNotice('请先勾选设备', 'err')
      return null
    }
    if (ids.length > BATCH_MAX) {
      setNotice(`单次${label}最多 ${BATCH_MAX} 台，当前选择 ${ids.length} 台`, 'err')
      return null
    }
    return ids
  }

  function _showBatchResults(title, results, verb) {
    restartTitle.value = title
    restartResults.value = results
    showRestartResults.value = true
    const okCount = results.filter(r => r.ok).length
    const failed = results.filter(r => !r.ok)
    if (!failed.length) {
      setNotice(`${verb}已下发：${okCount}/${results.length} 台`, 'ok')
    } else {
      setNotice(
        `${verb}已下发：${okCount}/${results.length} 台，${batchIssues(results)}，明细见弹窗`,
        okCount ? 'warn' : 'err'
      )
    }
  }

  function closeRestartResults() {
    showRestartResults.value = false
    restartResults.value = []
  }

  async function batchRestartSelected() {
    if (restartBusy.value) return
    const ids = _guardBatch('批量重启')
    if (!ids) return
    const expected = Object.fromEntries(ids.map(id => [id, devicesStore.selectedInstances[id]]))
    if (ids.some(id => !expected[id])) {
      setNotice('缺少设备身份，请取消选择并重新勾选设备。', 'warn')
      return
    }
    const seq = _sessionSeq
    const ok = await dialogStore.confirm({
      title: '批量重启设备',
      message:
        `确认重启所选 ${ids.length} 台设备？\n` +
        '设备重启期间将离线，短信/拨号/转发会中断；若设备 IP 变化可能失联，需重新扫描。\n' +
        `本次仅重启确认的 ${ids.length} 台。${targetSummary(ids)}`,
      confirmText: `重启 ${ids.length} 台`,
      danger: true
    })
    if (!ok || seq !== _sessionSeq || restartBusy.value) return
    if (selectedIds.value.length !== ids.length || ids.some(id => devicesStore.selectedInstances[id] !== expected[id])) {
      setNotice('设备或选择已变化，请重新勾选后确认。', 'warn')
      return
    }
    restartBusy.value = true
    try {
      const resp = await batchRestartDevices(ids, expected)
      if (seq !== _sessionSeq) return
      const data = (resp && resp.data) || {}
      const results = normalizeBatchResults(ids, data, 'restart')
      _showBatchResults(`批量重启结果（${ids.length} 台）`, results, '重启命令')
      await devicesStore.refresh()
    } catch (e) {
      if (seq !== _sessionSeq) return
      setNotice(apiErrorText(e, '批量重启失败'), 'err')
    } finally {
      if (seq === _sessionSeq) restartBusy.value = false
    }
  }

  async function batchSlotRestartSelected(slot) {
    if (restartBusy.value) return
    if (slot !== 1 && slot !== 2) {
      setNotice('卡槽须为 1 或 2', 'err')
      return
    }
    const ids = _guardBatch('批量卡槽重启')
    if (!ids) return
    const expected = Object.fromEntries(ids.map(id => [id, devicesStore.selectedInstances[id]]))
    if (ids.some(id => !expected[id])) {
      setNotice('缺少设备身份，请取消选择并重新勾选设备。', 'warn')
      return
    }
    const seq = _sessionSeq
    const ok = await dialogStore.confirm({
      title: '批量重启卡槽',
      message:
        `确认重启所选 ${ids.length} 台设备的 SIM${slot} 卡槽？\n` +
        '卡槽重启期间该卡将断网片刻，短信/拨号可能中断。\n' +
        `本次仅重启确认的 ${ids.length} 台 SIM${slot}。${targetSummary(ids)}`,
      confirmText: `重启 ${ids.length} 台卡槽`,
      danger: true
    })
    if (!ok || seq !== _sessionSeq || restartBusy.value) return
    if (selectedIds.value.length !== ids.length || ids.some(id => devicesStore.selectedInstances[id] !== expected[id])) {
      setNotice('设备或选择已变化，请重新勾选后确认。', 'warn')
      return
    }
    restartBusy.value = true
    try {
      const resp = await batchRestartSlot(ids, slot, expected)
      if (seq !== _sessionSeq) return
      const data = (resp && resp.data) || {}
      const results = normalizeBatchResults(ids, data, 'restart')
      _showBatchResults(`批量卡槽重启结果（SIM${slot}，${ids.length} 台）`, results, '卡槽重启命令')
      await devicesStore.refresh()
    } catch (e) {
      if (seq !== _sessionSeq) return
      setNotice(apiErrorText(e, '批量卡槽重启失败'), 'err')
    } finally {
      if (seq === _sessionSeq) restartBusy.value = false
    }
  }

  async function restartOne(device) {
    if (restartBusy.value) return
    const { id, instance_id: expected } = device
    if (!expected) {
      setNotice('缺少设备身份，请刷新并重新确认。', 'warn')
      return
    }
    const seq = _sessionSeq
    const ok = await dialogStore.confirm({
      title: '重启设备',
      message:
        `确认重启设备 ${displayName(device)}（${device.ip || ''}）？\n` +
        '重启期间设备离线；若 IP 变化可能失联，需重新扫描。',
      confirmText: '重启',
      danger: true
    })
    if (!ok || seq !== _sessionSeq || restartBusy.value) return
    restartBusy.value = true
    try {
      const resp = await restartDevice(id, expected)
      if (seq !== _sessionSeq) return
      const data = (resp && resp.data) || {}
      if (data.ok !== true) {
        setNotice(data.detail || data.error || '重启命令下发失败', 'err')
        return
      }
      setNotice(`重启命令已下发：${displayName(device)}，恢复情况以刷新后在线状态为准`, 'ok')
      await devicesStore.refresh()
    } catch (e) {
      if (seq !== _sessionSeq) return
      setNotice(apiErrorText(e, '重启命令下发失败'), 'err')
    } finally {
      if (seq === _sessionSeq) restartBusy.value = false
    }
  }

  async function slotRestartOne(device, slot) {
    if (restartBusy.value) return
    if (slot !== 1 && slot !== 2) {
      setNotice('卡槽须为 1 或 2', 'err')
      return
    }
    const { id, instance_id: expected } = device
    if (!expected) {
      setNotice('缺少设备身份，请刷新并重新确认。', 'warn')
      return
    }
    const seq = _sessionSeq
    const ok = await dialogStore.confirm({
      title: '重启卡槽',
      message: `确认重启设备 ${displayName(device)}（${device.ip || ''}）的 SIM${slot} 卡槽？该卡将断网片刻。`,
      confirmText: '重启卡槽',
      danger: true
    })
    if (!ok || seq !== _sessionSeq || restartBusy.value) return
    restartBusy.value = true
    try {
      const resp = await restartSlot(id, slot, expected)
      if (seq !== _sessionSeq) return
      const data = (resp && resp.data) || {}
      if (data.ok !== true) {
        setNotice(data.detail || data.error || '卡槽重启命令下发失败', 'err')
        return
      }
      setNotice(`卡槽重启命令已下发：${displayName(device)} SIM${slot}`, 'ok')
      await devicesStore.refresh()
    } catch (e) {
      if (seq !== _sessionSeq) return
      setNotice(apiErrorText(e, '卡槽重启命令下发失败'), 'err')
    } finally {
      if (seq === _sessionSeq) restartBusy.value = false
    }
  }

  const _pingBusyIds = new Set()
  async function pingOne(device) {
    if (_pingBusyIds.has(device.id)) return
    if (!device.instance_id) {
      setNotice('缺少设备身份，请刷新列表重新选择。', 'warn')
      return
    }
    _pingBusyIds.add(device.id)
    const seq = _sessionSeq
    try {
      const resp = await pingDevice(device.id, device.instance_id)
      if (seq !== _sessionSeq) return
      const data = (resp && resp.data) || {}
      if (data.ok !== true || data.instance_id !== device.instance_id) {
        setNotice(data.detail || data.error || `探活未确认：${displayName(device)}，设备身份或状态可能已变化`, 'err')
        return
      }
      const verified = data.status === 'online' && data.identity_verified === true
      setNotice(`探活：${displayName(device)} ${verified ? '在线且硬件身份已核实' : '可达，硬件身份未核实'}`, verified ? 'ok' : 'warn')
      await devicesStore.refresh()
    } catch (e) {
      if (seq !== _sessionSeq) return
      // 失败不翻绿：状态保持后端派生值，刷新列表核对。
      setNotice(apiErrorText(e, `探活失败：${displayName(device)}`), 'err')
      await devicesStore.refresh()
    } finally {
      _pingBusyIds.delete(device.id)
    }
  }

  // ---------- 批量 SIM ----------
  function openSimModal() {
    const ids = _guardBatch('批量 SIM 配置')
    if (!ids) return
    if (ids.some(id => !devicesStore.selectedInstances[id])) {
      setNotice('缺少设备身份，请取消选择并重新勾选设备。', 'warn')
      return
    }
    simInstances = Object.fromEntries(ids.map(id => [id, devicesStore.selectedInstances[id]]))
    simSlots.value = freshSlots()
    simPerDevice.value = false
    simDeviceRows.value = buildSimRows(ids, devicesStore.devices, devicesStore.selectedLabels)
    _simIds.value = ids
    simResults.value = []
    showSimModal.value = true
  }

  function closeSimModal() {
    if (simBusy.value) return
    showSimModal.value = false
    simSlots.value = freshSlots()
    simPerDevice.value = false
    simDeviceRows.value = []
    simResults.value = []
    _simIds.value = []; simInstances = null
  }

  function setSimPerDevice(mode) {
    if (simBusy.value) return
    simPerDevice.value = !!mode
  }

  // 逐台编辑：只下发改动的设备，相同 (sim1, sim2) 合并成一次批量请求。
  async function applySimPerDevice(ids, expected) {
    const { pending, error } = simChangePlan(simDeviceRows.value)
    if (error) {
      setNotice(error, 'err')
      return
    }
    if (!pending.length) {
      setNotice('没有修改任何号码', 'warn')
      return
    }
    const clearing = pending.some(p => p.sim1 === '' || p.sim2 === '')
    if (clearing || pending.length > 1) {
      const ok = await dialogStore.confirm({
        title: '核对 SIM 号码（逐台）',
        message: `将对 ${pending.length} 台设备逐台修改：${simChangeSummary(pending)}。`,
        confirmText: '确认修改',
        danger: clearing
      })
      if (!ok || expected !== simInstances || simBusy.value) return
    }
    simBusy.value = true
    const seq = _sessionSeq
    try {
      const results = []
      for (const group of groupSimChanges(pending)) {
        const payload = {
          ...group,
          expected_instances: Object.fromEntries(group.device_ids.map(id => [id, expected[id]]))
        }
        const resp = await batchSimDevices(payload)
        if (seq !== _sessionSeq) return
        const data = (resp && resp.data) || {}
        results.push(...normalizeBatchResults(group.device_ids, data, 'sim'))
      }
      simResults.value = results
      // 已成功的行把「当前值」刷新成提交值：重试只补下发失败的设备。
      for (const r of results) {
        if (!r.ok) continue
        const row = simDeviceRows.value.find(x => x.id === r.id)
        if (!row) continue
        row.orig1 = row.sim1.trim()
        row.orig2 = row.sim2.trim()
      }
      const okCount = results.filter(r => r.ok).length
      if (results.length && okCount === results.length) {
        setNotice(`SIM 配置完成：${okCount}/${results.length} 台已回读验证`, 'ok')
        simBusy.value = false
        closeSimModal()
      } else {
        setNotice(
          `SIM 配置完成：${okCount}/${results.length} 台成功，${batchIssues(results)}，明细见弹窗`,
          okCount ? 'warn' : 'err'
        )
      }
      await devicesStore.refresh()
    } catch (e) {
      if (seq !== _sessionSeq) return
      setNotice(apiErrorText(e, 'SIM 配置失败'), 'err')
    } finally {
      if (seq === _sessionSeq) simBusy.value = false
    }
  }

  async function applySimBatch() {
    if (simBusy.value) return
    const ids = [..._simIds.value]
    const expected = simInstances
    if (!ids.length) {
      setNotice('请先勾选设备', 'err')
      return
    }
    if (simPerDevice.value) {
      await applySimPerDevice(ids, expected)
      return
    }
    const changes = simSlots.value.map(({ action, number }) =>
      action === 'set' ? { action, number: number.trim() } : { action })
    if (changes.every(slot => slot.action === 'keep')) return
    for (const [index, slot] of changes.entries()) {
      if (slot.action === 'set' && !PHONE_RE.test(slot.number)) {
        setNotice(`SIM${index + 1} 号码格式不正确（5-15 位数字，可带 + 前缀）`, 'err')
        return
      }
    }
    const [sim1, sim2] = changes
    const clearing = changes.some(s => s.action === 'clear')
    if (clearing || ids.length > 1) {
      const actions = changes.map((s, i) => `SIM${i+1} ${s.action === 'keep' ? '保持不变' : s.action === 'clear' ? '清空' : '改为 ' + s.number}`)
      const ok = await dialogStore.confirm({
        title: '核对 SIM 号码',
        message: `将对所选 ${ids.length} 台设备执行：${actions.join('，')}。`,
        confirmText: '确认修改',
        danger: clearing
      })
      if (!ok || expected !== simInstances || simBusy.value) return
    }
    simBusy.value = true
    const seq = _sessionSeq
    try {
      const resp = await batchSimDevices({ device_ids: ids, sim1, sim2, expected_instances: expected })
      if (seq !== _sessionSeq) return
      const data = (resp && resp.data) || {}
      const results = normalizeBatchResults(ids, data, 'sim')
      simResults.value = results
      const okCount = results.filter(r => r.ok).length
      if (results.length && okCount === results.length) {
        setNotice(`SIM 配置完成：${okCount}/${results.length} 台已回读验证`, 'ok')
        simBusy.value = false
        closeSimModal()
      } else {
        setNotice(
          `SIM 配置完成：${okCount}/${results.length} 台成功，${batchIssues(results)}，明细见弹窗`,
          okCount ? 'warn' : 'err'
        )
      }
      await devicesStore.refresh()
    } catch (e) {
      if (seq !== _sessionSeq) return
      setNotice(apiErrorText(e, 'SIM 配置失败'), 'err')
    } finally {
      if (seq === _sessionSeq) simBusy.value = false
    }
  }

  // ---------- 批量转发（基础转发 forwardUrl/notifyUrl） ----------
  function openForwardModal() {
    const ids = _guardBatch('批量转发配置')
    if (!ids) return
    if (ids.some(id => !devicesStore.selectedInstances[id])) {
      setNotice('缺少设备身份，请取消选择并重新勾选设备。', 'warn')
      return
    }
    forwardInstances = Object.fromEntries(ids.map(id => [id, devicesStore.selectedInstances[id]]))
    _forwardIds.value = ids
    forwardResults.value = []
    showForwardModal.value = true
  }

  function closeForwardModal() {
    if (forwardBusy.value) return
    showForwardModal.value = false
    forwardResults.value = []
    _forwardIds.value = []
    forwardInstances = null
  }

  function _validateForwardUrl(label, value) {
    if (!value) return true
    let parsed
    try {
      parsed = new URL(value)
    } catch {
      setNotice(`${label} 不是合法 URL`, 'err')
      return false
    }
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
      setNotice(`${label} 仅支持 http/https`, 'err')
      return false
    }
    if (parsed.username || parsed.password) {
      setNotice(`${label} 不得包含账号密码`, 'err')
      return false
    }
    return true
  }

  async function applyForwardBatch() {
    if (forwardBusy.value) return
    const ids = [..._forwardIds.value]
    if (!ids.length) {
      setNotice('请先勾选设备', 'err')
      return
    }
    const forwardUrl = forwardUrlInput.value.trim()
    const notifyUrl = notifyUrlInput.value.trim()
    if (!forwardUrl && !notifyUrl) {
      setNotice('请至少填写转发地址或通知地址（避免误清空设备转发配置）', 'err')
      return
    }
    if (!_validateForwardUrl('转发地址', forwardUrl)) return
    if (!_validateForwardUrl('通知地址', notifyUrl)) return
    forwardBusy.value = true
    const seq = _sessionSeq
    try {
      const resp = await batchForwardDevices({ device_ids: ids, expected_instances: forwardInstances, forwardUrl, notifyUrl })
      if (seq !== _sessionSeq) return
      const data = (resp && resp.data) || {}
      const results = normalizeBatchResults(ids, data, 'forward')
      forwardResults.value = results
      // v5.1.1 复核 04：逐台 status=unconfirmed（或 unconfirmed 布尔）
      // 显示「未确认」，成功计数不含未确认；有未确认/失败保留弹窗明细。
      const counts = countForwardResults(results)
      const verified = results.filter(r => r.ok === true && r.verified === 'readback' && !r.unconfirmed && r.status !== 'unconfirmed').length
      const accepted = counts.ok - verified
      if (results.length === ids.length && verified === results.length) {
        setNotice(`转发配置完成：${verified}/${results.length} 台回读确认`, 'ok')
        forwardBusy.value = false
        closeForwardModal()
      } else {
        const parts = [`${verified}/${ids.length} 台回读确认`]
        if (accepted) parts.push(`${accepted} 台设备受理（未回读确认）`)
        if (counts.unconfirmed) parts.push(`${counts.unconfirmed} 台未确认（未计入成功）`)
        if (counts.failed) parts.push(`${counts.failed} 台失败`)
        setNotice(
          `转发配置结果：${parts.join('，')}，逐台明细见弹窗`,
          counts.ok || counts.unconfirmed ? 'warn' : 'err'
        )
      }
      await devicesStore.refresh()
    } catch (e) {
      if (seq !== _sessionSeq) return
      setNotice(apiErrorText(e, '转发配置失败'), 'err')
    } finally {
      if (seq === _sessionSeq) forwardBusy.value = false
    }
  }

  return {
    refresh,
    selectFailedResults,
    startScanAdd,
    cancelScanAdd,
    toggleSelectAll,
    toggleSelect,
    isSelected,
    renameDevice,
    setGroup,
    deleteDevice,
    batchDeleteSelected,
    restartBusy,
    showRestartResults,
    restartResults,
    restartTitle,
    closeRestartResults,
    batchRestartSelected,
    batchSlotRestartSelected,
    restartOne,
    slotRestartOne,
    pingOne,
    showSimModal,
    simTargetCount: computed(() => _simIds.value.length),
    simSlots,
    simPerDevice,
    simDeviceRows,
    simPendingCount: computed(() => simChangePlan(simDeviceRows.value).pending.length),
    setSimPerDevice,
    simResults,
    simBusy,
    openSimModal,
    closeSimModal,
    applySimBatch,
    showForwardModal,
    forwardTargetCount: computed(() => _forwardIds.value.length),
    forwardSelectionSnapshot: () => ({ ids: [..._forwardIds.value], instances: { ...forwardInstances } }),
    forwardUrlInput,
    notifyUrlInput,
    forwardResults,
    forwardBusy,
    openForwardModal,
    closeForwardModal,
    applyForwardBatch
  }
}
