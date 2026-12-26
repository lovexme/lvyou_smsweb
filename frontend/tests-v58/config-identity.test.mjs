import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'
import { ref, computed, reactive } from 'vue'
import { normalizeBatchResults, batchIssues, validPreview } from '../src/utils/responseContracts.js'

const source = file => readFileSync(new URL('../src/composables/' + file, import.meta.url), 'utf8')
const plain = value => JSON.parse(JSON.stringify(value))

function configHarness(previewIds = [7, 9]) {
  const calls = []
  const ids = ref([7, 9])
  const devices = reactive({ selectedInstances: { 7: 'off-page-instance', 9: 'current-instance' } })
  const ctx = {
    ref, computed, normalizeBatchResults, batchIssues, validPreview, BATCH_MAX: 64, apiErrorText: String,
    registerSessionReset() {}, useNotice: () => ({ setNotice() {} }),
    storeToRefs: () => ({ selectedIds: ids, selectedCount: computed(() => ids.value.length) }),
    useDevicesStore: () => devices,
    useDialogStore: () => ({ confirm: () => new Promise(resolve => { ctx.confirm = resolve }) }),
    async previewDeviceConfig(payload) {
      calls.push(['preview', plain(payload)])
      return { data: { preview_id: 'fixture', previews: previewIds.map(id => ({ id, ok: true, changed: true, replaced: '{}' })) } }
    },
    async writeDeviceConfig(payload) {
      calls.push(['write', plain(payload)])
      return { data: { results: [{ id: 7, ok: true }] } }
    },
    async readDeviceConfigs(payload, opts) {
      calls.push(['read', plain(payload), opts])
      return { data: { configs: [] } }
    }
  }
  const code = source('useConfigBatch.js')
  runInNewContext(code.slice(code.indexOf('const showConfigModal')).replaceAll('export function ', 'function ') +
    '\nglobalThis.config = useConfigBatch();', ctx)
  return { ctx, config: ctx.config, calls, devices, ids }
}

test('config preview uses captured off-page identities; replaced selection cannot be submitted', async () => {
  const { config, calls, devices } = configHarness()
  config.openConfigModal()
  config.configPattern.value = 'old'
  config.configReplacement.value = 'new'
  await config.previewConfig()
  assert.deepEqual(calls[0][1].expected_instances, { 7: 'off-page-instance', 9: 'current-instance' })
  assert.equal(config.configCanWrite.value, true)
  devices.selectedInstances[9] = 'replacement-instance'
  assert.equal(config.configCanWrite.value, false)
  await config.writeConfigs()
  assert.equal(calls.length, 1)
})

test('config confirmation is stale if selection or session changes while dialog open', async () => {
  const { config, calls, devices, ctx } = configHarness()
  config.openConfigModal()
  config.configPattern.value = 'old'
  await config.previewConfig()
  const pending = config.writeConfigs()
  devices.selectedInstances[7] = 'replacement'
  ctx.confirm(true)
  await pending
  assert.equal(calls.length, 1)
  config.closeConfigModal()
  config.openConfigModal()
  const reveal = config.readConfigs({ reveal: true })
  runInNewContext('resetConfigBatchSession()', ctx)
  ctx.confirm(true)
  await reveal
  assert.equal(calls.length, 1)
})

test('basic forwarding captures identity at modal open, not when dispatching', async () => {
  const calls = []
  const ctx = {
    normalizeBatchResults, _guardBatch: () => [7, 9], setNotice() {}, ref, URL,
    devicesStore: { selectedInstances: { 7: 'old-before-modal', 9: 'off-page' }, refresh() {} },
    _forwardIds: ref([]), forwardInstances: null, forwardResults: ref([]), showForwardModal: ref(false),
    forwardBusy: ref(false), forwardUrlInput: ref('https://example.com/path'), notifyUrlInput: ref(''),
    _sessionSeq: 0, countForwardResults: () => ({ ok: 0, failed: 0, unconfirmed: 0 }), apiErrorText: String,
    async batchForwardDevices(payload) {
      calls.push(plain(payload))
      return { data: { results: [] } }
    }
  }
  const code = source('useDeviceActions.js')
  const start = code.indexOf('function openForwardModal()')
  const end = code.indexOf('\n  return {', start)
  assert.ok(start > 0 && end > start)
  runInNewContext(code.slice(start, end), ctx)
  ctx.openForwardModal()
  ctx.devicesStore.selectedInstances[7] = 'new-after-modal'
  await ctx.applyForwardBatch()
  assert.deepEqual(calls[0].expected_instances, { 7: 'old-before-modal', 9: 'off-page' })
})

test('missing, duplicate or unexpected preview ids invalidate a prior confirmation', async () => {
  for (const invalid of [[7], [7, 7], [7, 9, 11], []]) {
    const ids = [7, 9]
    const { config, calls } = configHarness(ids)
    config.openConfigModal()
    config.configPattern.value = 'old'
    await config.previewConfig()
    assert.equal(config.configCanWrite.value, true)
    ids.splice(0, ids.length, ...invalid)
    await config.previewConfig()
    assert.equal(config.configCanWrite.value, false)
    await config.writeConfigs()
    assert.equal(calls.length, 2)
  }
})
