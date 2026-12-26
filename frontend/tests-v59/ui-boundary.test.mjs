import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'
import {
  validateInboxPage, validateSentPage, validateMarkRead, validateBackupAction,
  validateDatabaseReport, validateDatabaseVerify, validateDatabaseCreate
} from '../src/utils/responseContracts.js'
import { forwardResultLabel } from '../src/utils/v511.js'

const read = rel => readFileSync(new URL('../src/' + rel, import.meta.url), 'utf8')
const ref = value => ({ value })
const event = (key, target = null) => ({ key, target, defaultPrevented: false, preventDefault() { this.defaultPrevented = true }, stopPropagation() {} })

test('handled listbox Space and native options never trigger dashboard global selection', () => {
  let toggles = 0
  const ctx = { onMounted() {}, onBeforeUnmount() {}, document: { querySelector: () => null } }
  runInNewContext(read('composables/useKeyboardShortcuts.js').replace(/^import[^\n]+\n/, '').replace(/export function /g, 'function '), ctx)
  const { handleKeydown } = ctx.useKeyboardShortcuts({ space: () => toggles++ })
  const senderSpace = event(' ', { closest: () => false })
  senderSpace.preventDefault()
  handleKeydown(senderSpace)
  handleKeydown(event(' ', { closest: sel => sel.includes('[role="option"]') }))
  handleKeydown(event(" ", { closest: sel => sel.includes("summary") }))
  assert.equal(toggles, 0)
  handleKeydown(event(' '))
  assert.equal(toggles, 1)
})

test('Escape is consumed once even when Confirm and Detail listeners share window', () => {
  let cancelled = 0, detailClosed = 0
  const confirm = read('components/ConfirmModal.vue')
  const detail = read('components/DetailModal.vue')
  const confirmCtx = { confirmState: ref({}), cancel() { cancelled++; confirmCtx.confirmState.value = null } }
  runInNewContext(confirm.slice(confirm.indexOf('function onKeydown('), confirm.indexOf('onMounted(() => window.addEventListener')), confirmCtx)
  const detailCtx = { dialogStore: { get confirmState() { return confirmCtx.confirmState.value }, promptState: null }, emit(type) { if (type === 'close') detailClosed++ } }
  runInNewContext(detail.slice(detail.indexOf('function onKeydown('), detail.indexOf('onMounted(() => window.addEventListener')), detailCtx)
  let e = event('Escape')
  confirmCtx.onKeydown(e)
  detailCtx.onKeydown(e)
  assert.equal(cancelled, 1)
  assert.equal(detailClosed, 0)
  detailCtx.onKeydown(event('Escape'))
  assert.equal(detailClosed, 1)
  detailClosed = 0; confirmCtx.confirmState.value = {}; e = event('Escape')
  detailCtx.onKeydown(e); confirmCtx.onKeydown(e)
  assert.equal(cancelled, 2); assert.equal(detailClosed, 0)
})

test('inbox rejects HTML, empty object, missing count and invalid rows before mutation', () => {
  const page = { items: [{ id: 1, is_read: false, content: 'fixture', peer: 'fixture' }], total: 1, page: 1, page_size: 20, pages: 1, unread_count: 1, retention_days: 90 }
  assert.equal(validateInboxPage(page), page)
  const sent = { ...page, items: [{ id: 2, content: 'fixture', phone: 'fixture', status: 'accepted', parts: [] }], unmatched_count: 0, unmatched_events: [] }
  assert.equal(validateSentPage(sent), sent)
  for (const bad of ['<!doctype html>', {}, { ...page, unread_count: undefined }, { ...page, items: [null] }]) assert.throws(() => validateInboxPage(bad))
  for (const bad of ['<!doctype html>', {}, { ...sent, unmatched_count: undefined }]) assert.throws(() => validateSentPage(bad))
  for (const bad of ['<!doctype html>', {}, { ok: true }, { ok: true, unread_count: -1 }]) assert.throws(() => validateMarkRead(bad))
  assert.deepEqual(validateMarkRead({ ok: true, unread_count: 0 }), { ok: true, unread_count: 0 })
  assert.throws(() => validateMarkRead({ ok: true, unread_count: 0 }, true))
  assert.equal(validateMarkRead({ ok: true, unread_count: 0, updated: 1 }, true).updated, 1)
})

test('backup cannot acknowledge malformed create/restore/compare or clear list with missing envelope', () => {
  for (const action of ['list', 'compare', 'create', 'restore']) {
    for (const bad of ['<html>', {}, { ok: true }]) assert.throws(() => validateBackupAction(action, bad))
  }
  assert.equal(validateBackupAction('create', { ok: true, snapshot_id: 2 }).snapshot_id, 2)
  assert.equal(validateBackupAction('restore', { ok: true, changed: false }).changed, false)
  assert.throws(() => validateBackupAction('restore', { ok: true, changed: true }))
  assert.equal(validateBackupAction('list', { ok: true, items: [], confirmed: true, more: false }).confirmed, true)
  assert.throws(() => validateBackupAction('compare', { ok: true, changed: true, revision: 'fixture', added: [] }))
})

test('database strict report/receipt permits recoverable older copy, rejects unproved manual create', () => {
  const row = { name: 'manual-1.sqlite', ts: 1, size: 256, auto: false, health: 'recoverable' }
  const report = { policy: { hours: 0, keep: 7 }, policy_invalid: false, directory: 'fixture', total: 1, items: [row] }
  assert.equal(validateDatabaseReport(report), report)
  assert.deepEqual(validateDatabaseVerify({ name: row.name, health: 'recoverable' }, row.name), { name: row.name, health: 'recoverable' })
  for (const bad of ['<html>', {}, { ...report, policy: {} }, { ...report, items: [{}] }]) assert.throws(() => validateDatabaseReport(bad))
  assert.throws(() => validateDatabaseCreate(report, report))
  const created = { ...report, created_snapshot: 'manual-2.sqlite', total: 2, items: [row, { ...row, name: 'manual-2.sqlite', ts: 2, health: 'verified' }] }
  assert.equal(validateDatabaseCreate(created, report), created)
  assert.throws(() => validateDatabaseCreate({ ...created, created_snapshot: row.name }, report))
  assert.throws(() => validateDatabaseCreate({ ...created, created_snapshot: null }, report))
})

test('forward receipt distinguishes device acknowledgement from exact readback', () => {
  assert.match(forwardResultLabel({ ok: true, status: 'ok', confirmation: 'device_response' }), /未回读确认/)
  assert.match(forwardResultLabel({ ok: true, status: 'ok', verified: 'readback' }), /回读确认/)
})

test('detail open and all Top5 responses bind instance, stale SIM save cannot publish notice or refresh', async () => {
  const notices = []
  let refreshes = 0, saveRelease
  const loading = ref(false), calls = []
  const ctx = {
    ref, reactive: x => x,
    useLoading: () => loading,
    useNotice: () => ({ setNotice: (...x) => notices.push(x) }),
    useDevicesStore: () => ({ refresh: async () => refreshes++ }),
    useDialogStore: () => ({}), registerSessionReset() {},
    ensureOk: d => d, requireOk: d => { if (d?.ok !== true) throw Error('bad'); return d },
    errText: (e, f) => f, unwrap: d => d,
    fetchDeviceDetail: async (id, expected) => { calls.push(['detail', id, expected]); return { device: { id, instance_id: 'A' }, wifilist: [] } },
    fetchDeviceStat: async (id, expected) => { calls.push(['stat', id, expected]); return { ok: true, deviceId: id, instance_id: 'B', stat: { fixture: 'other' } } },
    fetchDeviceCard: async (id, slot, expected) => { calls.push(['card', id, expected]); return { ok: true, deviceId: id, instance_id: 'B', card: {} } },
    fetchHttpLogSwitch: async (id, expected) => { calls.push(['switch', id, expected]); return { ok: true, deviceId: id, instance_id: 'B', value: true } },
    fetchHttpLogCount: async (id, expected) => { calls.push(['count', id, expected]); return { ok: true, deviceId: id, instance_id: 'A', count: 1 } },
    fetchHttpLogEntry: async (id, idx, kind, expected) => { calls.push(['entry', id, expected]); return { ok: true, deviceId: id, instance_id: 'B', entry: {} } },
    fetchWifiStore: async (id, expected) => { calls.push(['wifi', id, expected]); return { ok: true, deviceId: id, instance_id: 'B', wifilist: [] } },
    pingDevice: async (id, expected) => { calls.push(['ping', id, expected]); return { ok: true, deviceId: id, instance_id: 'B', status: 'online' } },
    saveDeviceSim: async () => new Promise(resolve => { saveRelease = resolve })
  }
  const code = read('composables/useDetail.js').replace(/^import[\s\S]*?from '\.\/useNotice'\n/m, '').replace(/export function /g, 'function ')
  runInNewContext(code, ctx)
  const detail = ctx.useDetail()
  await detail.showDetail({ id: 1, instance_id: 'B' })
  assert.equal(detail.showDetailModal.value, false)
  await detail.showDetail({ id: 1, instance_id: 'A' })
  assert.equal(detail.deviceDetail.value.device.instance_id, 'A')
  await detail.loadStat(); assert.equal(detail.statData.value, null); assert.match(detail.statError.value, /身份/)
  await detail.loadCard(1); assert.equal(detail.cardData[1], null)
  await detail.loadLogMeta(); assert.equal(detail.logSwitch.value, null); assert.equal(detail.logCount.value, null)
  await detail.loadLogEntry(0); assert.equal(detail.logEntry.value, null)
  await detail.refreshWifi(); assert.match(detail.deviceDetail.value.wifi_error, /身份/)
  await detail.pingAction(); assert.equal(detail.deviceDetail.value.device.status, undefined)
  assert.equal(calls.slice(2).every(([,id,expected]) => id===1 && expected==='A'), true)
  const pending = detail.saveSimSingle()
  assert.equal(loading.value, true)
  detail.closeDetailModal()
  await detail.showDetail({ id: 2, instance_id: 'A' })
  const lastNotices = notices.length
  saveRelease({ ok: true })
  await pending
  assert.equal(notices.length, lastNotices)
  assert.equal(refreshes, 0)
  assert.equal(detail.deviceDetail.value.device.id, 2)
})

test('explicit resend confirmation cannot resume on changed form, session or unmounted page', async () => {
  let release, sent = 0, generation = 1, liveSession = true
  const warnings = []
  const ctx = { currentSessionGeneration: () => generation,
    dashboardMounted: true, authStore: { status: 'authed', verifyCurrentSession: async () => liveSession },
    commMode: ref('sms'), fromSelected: ref('1|1|12345|A'), toPhone: ref('23456'), content: ref('fixture'), smsPending: ref('unknown'),
    dialogStore: { confirm: async () => new Promise(r => { release = r }) },
    useNoticeStore: () => ({ set: text => warnings.push(text) }),
    sendAgain: async () => sent++
  }
  const code = read('views/DashboardView.vue')
  runInNewContext(code.slice(code.indexOf('async function confirmResend('), code.indexOf('async function handleLogout(')), ctx)
  let request = ctx.confirmResend(); ctx.content.value = 'changed'; release(true); await request
  assert.equal(sent, 0); assert.equal(warnings.length, 1)
  request = ctx.confirmResend(); generation++; release(true); await request
  assert.equal(sent, 0)
  request = ctx.confirmResend(); ctx.dashboardMounted = false; release(true); await request
  assert.equal(sent, 0)
  ctx.dashboardMounted = true
  liveSession = false
  request = ctx.confirmResend(); release(true); await request
  assert.equal(sent, 0)
  liveSession = true
  request = ctx.confirmResend(); release(true); await request
  assert.equal(sent, 1)
})
