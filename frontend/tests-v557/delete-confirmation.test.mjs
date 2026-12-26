import test from 'node:test'
import { normalizeBatchResults } from '../src/utils/responseContracts.js'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

// Drive production confirmation handlers with a deferred dialog, without a browser.
function load(ctx, file, start, end) {
  const src = readFileSync(new URL('../src/' + file, import.meta.url), 'utf8')
  const at = src.indexOf(start)
  assert.ok(at >= 0 && src.indexOf(end, at) > at)
  runInNewContext(src.slice(at, src.indexOf(end, at)), ctx)
}
function actions() {
  const calls = []
  const ctx = {
    calls, _sessionSeq: 1, BATCH_MAX: 64, displayName: () => 'A', setNotice() {},
    selectedIds: { value: [7, 9] },
    dialogStore: { confirm: () => new Promise(resolve => { ctx.finish = resolve }) },
    devicesStore: {
      selectedInstances: { 7: 'previous-page', 9: 'current' },
      devices: [{ id: 9, instance_id: 'current' }],
      deleteOne: (...args) => calls.push(args), batchDeleteSelected: (...args) => calls.push(args)
    }
  }
  load(ctx, 'composables/useDeviceActions.js', 'async function deleteDevice(', 'function _showBatchResults(')
  return ctx
}

test('single delete requires the same instance and session after confirmation', async () => {
  const ctx = actions()
  await ctx.deleteDevice({ id: 9 })
  assert.equal(ctx.finish, undefined)
  for (const change of [() => ctx._sessionSeq++, () => { ctx.devicesStore.devices[0].instance_id = 'new' }]) {
    const done = ctx.deleteDevice(ctx.devicesStore.devices[0])
    change()
    ctx.finish(true)
    await done
  }
  assert.deepEqual(ctx.calls, [])
})

test('batch delete retains off-page bindings and cancels on replacement or selection change', async () => {
  const ctx = actions()
  const done = ctx.batchDeleteSelected()
  ctx.finish(true)
  await done
  assert.deepEqual(JSON.parse(JSON.stringify(ctx.calls)), [[[7, 9], { 7: 'previous-page', 9: 'current' }]])
  for (const mutate of [
    c => { c.devicesStore.devices[0].instance_id = 'replacement' },
    c => { c.devicesStore.selectedInstances[7] = 'replacement' },
    c => { c.selectedIds.value.pop() },
    c => { c._sessionSeq++ }
  ]) {
    const c = actions()
    const pending = c.batchDeleteSelected()
    mutate(c)
    c.finish(true)
    await pending
    assert.deepEqual(c.calls, [])
  }
})

test('a closed, replaced or unbound WiFi detail cannot dispatch a delayed confirmation', async () => {
  const ctx = {
    currentId: () => 9, wifiSsid: () => 'test', isCurrentWifi: () => false, busy: {},
    deviceDetail: { value: { device: { id: 9 } } }, detailSeq: 0, setNotice() {},
    calls: 0, deleteWifi() { ctx.calls++ },
    dialog: { confirm: () => new Promise(resolve => { ctx.finish = resolve }) }
  }
  load(ctx, 'composables/useDetail.js', 'async function deleteWifiAction(', 'async function restartDeviceAction(')
  await ctx.deleteWifiAction()
  assert.equal(ctx.finish, undefined)
  ctx.deviceDetail.value.device.instance_id = 'old'
  for (const change of [() => ctx.detailSeq++, () => { ctx.deviceDetail.value.device.instance_id = 'new' }]) {
    const pending = ctx.deleteWifiAction()
    change()
    ctx.finish(true)
    await pending
  }
  assert.equal(ctx.calls, 0)
})

test('partial and stale batch replies never clear an unconfirmed or newly selected device', async () => {
  const ctx = {
    normalizeBatchResults, BATCH_MAX: 64, selectedIds: {value: [7,8,9]}, selectedInstances: {value: { 7:'a',8:'b',9:'c' }},
    replaceSelection(ids) { ctx.selectedIds.value = ids }, useNoticeStore: () => ({ set() {} }),
    batchDeleteDevices: () => new Promise(resolve => { ctx.reply = resolve }), refresh() {}
  }
  load(ctx, 'stores/devices.js', 'let deleteSession = ', '  // 会话失效/登出时')
  const targets = [7,8,9], bindings = { 7:'a',8:'b',9:'c' }
  const done = ctx.batchDeleteSelected(targets, bindings)
  ctx.selectedInstances.value[8] = 'replacement'
  ctx.reply({data:{results:[{id:7,ok:true},{id:8,ok:true}]}})
  await done
  assert.deepEqual(ctx.selectedIds.value, [8,9])
  const late = ctx.batchDeleteSelected([9], {9:'c'})
  runInNewContext('deleteSession++', ctx)
  ctx.reply({data:{results:[{id:9,ok:true}]}})
  await late
  assert.deepEqual(ctx.selectedIds.value, [8,9])
})
