import { normalizeBatchResults, batchIssues, validPreview } from '../utils/responseContracts'
import { computed, ref } from 'vue'
import { storeToRefs } from 'pinia'

import {
  BATCH_MAX,
  apiErrorText,
  previewConfigPreset,
  previewDeviceConfig,
  readDeviceConfigs,
  writeConfigPreset,
  writeDeviceConfig
} from '../api/endpoints'
import { useDevicesStore, useDialogStore } from '../stores'
import { registerSessionReset } from '../utils/sessionReset'
import { useNotice } from './useNotice'

// 批量配置读/预览/写/预设。阶段3对齐：
// - preview/preset preview 取 preview_id，write 原样回传快照
//   （设备集+mode+参数绑为不可变快照，确认集=执行集，修 F-19/F-22）；
// - read 默认打码，reveal 须强确认（reveal+confirm，后端审计）；
// - write 逐台展示 rollback/rolled_back/snapshot_id，不只看 HTTP 200，
//   部分失败保留弹窗与明细；
// - 表单/选择变更使旧预览失效。
const showConfigModal = ref(false)
const configStep = ref('read') // read | edit | preview | result
const configData = ref([])
const configPattern = ref('')
const configReplacement = ref('')
const configFlags = ref('s')
const configPreviewData = ref([])
const configWriteResults = ref([])
const configExpandedIds = ref([])
const configMode = ref('regex') // regex | clean_message_templates
const configBusy = ref(false)
const configRevealed = ref(false)

// 预览快照 {ids, mode, pattern, replacement, flags, preset, previewId}
const _snapshot = ref(null)
let _selection = null
let _seq = 0

// P1-14 会话失效/登出统一清理：明文配置数据、正则/替换文本（可能
// 含密钥）、预览/写入结果与 revealed 标记全部清并关弹窗；_seq++
// 使在途响应作废。重登后看明文必须重新强确认+审计。
export function resetConfigBatchSession() {
  _seq++
  showConfigModal.value = false
  configStep.value = 'read'
  configData.value = []
  configPattern.value = ''
  configReplacement.value = ''
  configFlags.value = 's'
  configPreviewData.value = []
  configWriteResults.value = []
  configExpandedIds.value = []
  configMode.value = 'regex'
  configBusy.value = false
  configRevealed.value = false
  _snapshot.value = null
  _selection = null
}
registerSessionReset(resetConfigBatchSession)

function diffLines(original, replaced) {
  const oLines = (original || '').split('\n')
  const rLines = (replaced || '').split('\n')
  const maxLen = Math.max(oLines.length, rLines.length)
  const lines = []
  for (let i = 0; i < maxLen; i++) {
    const o = oLines[i] !== undefined ? oLines[i] : ''
    const r = rLines[i] !== undefined ? rLines[i] : ''
    if (o === r) {
      lines.push({ type: 'same', text: o })
    } else {
      if (o) lines.push({ type: 'del', text: o })
      if (r) lines.push({ type: 'add', text: r })
    }
  }
  return lines
}

export function useConfigBatch() {
  const { setNotice } = useNotice()
  const devicesStore = useDevicesStore()
  const dialogStore = useDialogStore()
  const { selectedIds, selectedCount } = storeToRefs(devicesStore)

  const configPreviewStale = computed(() => {
    const snap = _snapshot.value
    if (!snap) return false
    if (configMode.value !== snap.mode) return true
    if (snap.mode === 'regex') {
      if (configPattern.value !== snap.pattern) return true
      if (configReplacement.value !== snap.replacement) return true
      if (configFlags.value !== snap.flags) return true
    }
    const current = [...selectedIds.value].sort((a, b) => a - b)
    const confirmed = [...snap.ids].sort((a, b) => a - b)
    return current.length !== confirmed.length || current.some((id, i) => id !== confirmed[i] || devicesStore.selectedInstances[id] !== snap.instances[id])
  })

  const configCanWrite = computed(
    () =>
      Boolean(_snapshot.value && _snapshot.value.previewId) &&
      !configPreviewStale.value &&
      !configBusy.value &&
      configPreviewData.value.some(item => item.ok && item.changed)
  )

  function _guardSelection() {
    if (!selectedCount.value) {
      setNotice('请先勾选设备', 'err')
      return null
    }
    if (selectedCount.value > BATCH_MAX) {
      setNotice(`单次批量配置最多 ${BATCH_MAX} 台，当前选择 ${selectedCount.value} 台`, 'err')
      return null
    }
    return [...selectedIds.value]
  }

  function openConfigModal() {
    if (configBusy.value) return
    const ids = _guardSelection()
    if (!ids) return
    if (ids.some(id => !devicesStore.selectedInstances[id])) {
      setNotice('缺少设备身份，请取消选择并重新勾选设备。', 'warn')
      return
    }
    _seq++
    _selection = { ids, instances: Object.fromEntries(ids.map(id => [id, devicesStore.selectedInstances[id]])) }
    configStep.value = 'read'
    configData.value = []
    configPattern.value = ''
    configReplacement.value = ''
    configFlags.value = 's'
    configPreviewData.value = []
    configWriteResults.value = []
    configExpandedIds.value = []
    configMode.value = 'regex'
    configRevealed.value = false
    _snapshot.value = null
    showConfigModal.value = true
  }

  function closeConfigModal() {
    if (configBusy.value) return
    showConfigModal.value = false
    configData.value = []
    configPreviewData.value = []
    configWriteResults.value = []
    configExpandedIds.value = []
    configRevealed.value = false
    _snapshot.value = null
    _selection = null
    _seq++
  }

  function confirmedSelection() {
    const selection = _selection
    if (!selection || selectedIds.value.length !== selection.ids.length ||
      selection.ids.some(id => !selectedIds.value.includes(id) ||
        devicesStore.selectedInstances[id] !== selection.instances[id])) {
      setNotice('设备选择已改变，请关闭弹窗并重新勾选设备。', 'warn')
      return null
    }
    return selection
  }

  async function readConfigs(options = {}) {
    if (configBusy.value) return
    const selection = confirmedSelection()
    if (!selection) return
    const { ids, instances } = selection
    const reveal = Boolean(options && options.reveal)
    if (reveal) {
      const ok = await dialogStore.confirm({
        title: '查看未打码配置',
        message:
          `将读取 ${ids.length} 台设备的完整配置（含 WiFi 密码等密钥明文），` +
          '本次查看会被审计记录。确认继续？',
        confirmText: '查看明文',
        danger: true
      })
      if (!ok || selection !== _selection || configBusy.value || !confirmedSelection()) return
    }
    const seq = ++_seq
    configBusy.value = true
    try {
      const resp = await readDeviceConfigs({ device_ids: ids, expected_instances: instances }, reveal ? { reveal: true, confirm: true } : {})
      if (seq !== _seq) return
      const data = (resp && resp.data) || {}
      configData.value = normalizeBatchResults(ids, data, 'configRead')
      configRevealed.value = reveal
      configStep.value = 'edit'
      const firstOk = configData.value.find(item => item.ok)
      configExpandedIds.value = firstOk ? [firstOk.id] : []
      const okCount = configData.value.filter(item => item.ok).length
      setNotice(
        `读取完成：${okCount}/${configData.value.length} 台${reveal ? '（未打码）' : '（已打码）'}`,
        okCount === configData.value.length ? 'info' : 'warn'
      )
    } catch (e) {
      if (seq !== _seq) return
      setNotice(apiErrorText(e, '读取配置失败'), 'err')
    } finally {
      if (seq === _seq) configBusy.value = false
    }
  }

  function toggleConfigExpand(id) {
    const idx = configExpandedIds.value.indexOf(id)
    if (idx > -1) {
      configExpandedIds.value.splice(idx, 1)
    } else {
      configExpandedIds.value.push(id)
    }
  }

  function _applyPreviewResponse(data, snapshot) {
    const preview = normalizeBatchResults(snapshot.ids, data, 'configPreview')
    if (!validPreview(snapshot.ids, data, preview)) {
      _snapshot.value = null
      configPreviewData.value = []
      setNotice('预览结果不完整或目标不符，无法写入，请重新预览', 'err')
      return false
    }
    _snapshot.value = { ...snapshot, previewId: data.preview_id }
    configPreviewData.value = preview
    configWriteResults.value = []
    configStep.value = 'preview'
    const firstChanged = configPreviewData.value.find(item => item.ok && item.changed)
    const firstResult = firstChanged || configPreviewData.value[0]
    configExpandedIds.value = firstResult ? [firstResult.id] : []
    return true
  }

  async function previewConfig() {
    if (configBusy.value) return
    const selection = confirmedSelection()
    if (!selection) return
    const { ids, instances } = selection
    if (!configPattern.value.trim()) {
      setNotice('请输入正则表达式', 'err')
      return
    }
    const snapshot = {
      ids,
      instances,
      mode: 'regex',
      pattern: configPattern.value,
      replacement: configReplacement.value,
      flags: configFlags.value
    }
    const seq = ++_seq
    configBusy.value = true
    try {
      const resp = await previewDeviceConfig({
        device_ids: snapshot.ids,
        expected_instances: snapshot.instances,
        pattern: snapshot.pattern,
        replacement: snapshot.replacement,
        flags: snapshot.flags
      })
      if (seq !== _seq) return
      configMode.value = 'regex'
      if (_applyPreviewResponse((resp && resp.data) || {}, snapshot)) {
        const changed = configPreviewData.value.filter(item => item.ok && item.changed).length
        const failed = configPreviewData.value.filter(item => !item.ok).length
        setNotice(
          `预览完成：${changed} 台有变更${failed ? `，${failed} 台预览失败` : ''}（内容已打码）`,
          failed ? 'warn' : 'info'
        )
      }
    } catch (e) {
      if (seq !== _seq) return
      _snapshot.value = null
      setNotice(apiErrorText(e, '预览失败'), 'err')
    } finally {
      if (seq === _seq) configBusy.value = false
    }
  }

  async function previewCleanMessageTemplates() {
    if (configBusy.value) return
    const selection = confirmedSelection()
    if (!selection) return
    const { ids, instances } = selection
    const snapshot = { ids, instances, mode: 'clean_message_templates', preset: 'clean_message_templates' }
    const seq = ++_seq
    configBusy.value = true
    try {
      const resp = await previewConfigPreset({ device_ids: snapshot.ids, expected_instances: snapshot.instances, preset: snapshot.preset })
      if (seq !== _seq) return
      configMode.value = 'clean_message_templates'
      if (_applyPreviewResponse((resp && resp.data) || {}, snapshot)) {
        const changed = configPreviewData.value.filter(item => item.ok && item.changed).length
        const failed = configPreviewData.value.filter(item => !item.ok).length
        setNotice(
          `简洁模板预览完成：${changed} 台有变更${failed ? `，${failed} 台预览失败` : ''}（内容已打码）`,
          failed ? 'warn' : 'info'
        )
      }
    } catch (e) {
      if (seq !== _seq) return
      _snapshot.value = null
      setNotice(apiErrorText(e, '预览失败'), 'err')
    } finally {
      if (seq === _seq) configBusy.value = false
    }
  }

  async function writeConfigs() {
    if (configBusy.value) return
    const snap = _snapshot.value
    if (!snap || !snap.previewId) {
      setNotice('请先预览确认后再写入', 'warn')
      return
    }
    if (configPreviewStale.value) {
      setNotice('参数或选择已变更，预览已失效，请重新预览', 'warn')
      return
    }
    const changedCount = configPreviewData.value.filter(item => item.ok && item.changed).length
    if (!changedCount) {
      setNotice('预览没有发现可写入的变更', 'warn')
      return
    }
    const modeText = snap.mode === 'clean_message_templates' ? '应用简洁消息模板' : '按正则替换'
    const ok = await dialogStore.confirm({
      title: '确认写入配置',
      message:
        `确认对预览的 ${snap.ids.length} 台设备写入配置？\n` +
        `本次操作：${modeText}，其中 ${changedCount} 台有变更将写入，其余无变更/预览失败不写入。\n` +
        '写入前会落快照，写后回读校验，失败自动回滚并报告回滚结果。',
      confirmText: '写入',
      danger: true
    })
    if (!ok || snap !== _snapshot.value || configBusy.value || configPreviewStale.value) return
    const seq = ++_seq
    configBusy.value = true
    try {
      // 执行集 = 预览快照，原样回传 preview_id 与参数。
      const resp =
        snap.mode === 'clean_message_templates'
          ? await writeConfigPreset(snap.ids, snap.preset, snap.previewId)
          : await writeDeviceConfig({
              device_ids: [...snap.ids],
              pattern: snap.pattern,
              replacement: snap.replacement,
              flags: snap.flags,
              preview_id: snap.previewId
            })
      if (seq !== _seq) return
      const data = (resp && resp.data) || {}
      const results = normalizeBatchResults(snap.ids, data, 'config')
      configWriteResults.value = results
      configStep.value = 'result'
      // preview_id 已消费，作废快照；再次写入必须重新预览。
      _snapshot.value = null
      const okCount = results.filter(item => item.ok).length
      const rolledBack = results.filter(item => item.rolled_back || item.rollback === 'ok').length
      const rollbackFailed = results.filter(item => item.rollback === 'failed').length
      const parts = [`${okCount}/${results.length} 台成功`]
      if (okCount < results.length) parts.push(batchIssues(results))
      if (rolledBack) parts.push(`${rolledBack} 台已回滚原配置`)
      if (rollbackFailed) parts.push(`${rollbackFailed} 台回滚失败，需人工处理（见快照 id）`)
      setNotice(
        '配置写入完成：' + parts.join('；'),
        rollbackFailed ? 'err' : okCount === results.length ? 'ok' : 'warn'
      )
    } catch (e) {
      if (seq !== _seq) return
      // 整批被拒（无 preview_id 400 / 快照不一致 409 / 过期）：保留预览明细，
      // 作废快照要求重新预览，不假装已写入。
      _snapshot.value = null
      setNotice(apiErrorText(e, '写入失败'), 'err')
    } finally {
      if (seq === _seq) configBusy.value = false
    }
  }

  return {
    showConfigModal,
    configStep,
    configData,
    configPattern,
    configReplacement,
    configFlags,
    configPreviewData,
    configWriteResults,
    configExpandedIds,
    configMode,
    configBusy,
    configRevealed,
    configCanWrite,
    configPreviewStale,
    diffLines,
    openConfigModal,
    closeConfigModal,
    readConfigs,
    toggleConfigExpand,
    previewConfig,
    previewCleanMessageTemplates,
    writeConfigs
  }
}
