import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

function loadSlice(ctx, file, start, end) {
  const src = readFileSync(new URL('../src/' + file, import.meta.url), 'utf8')
  const at = src.indexOf(start)
  const to = end ? src.indexOf(end, at) : src.length
  assert.ok(at >= 0 && to > at, `slice not found in ${file}: ${start} .. ${end}`)
  runInNewContext(src.slice(at, to), ctx)
}

function makeWifiCtx({ deleteError, rereadOk = true, afterList = [] } = {}) {
  const notices = []
  let refreshCalls = 0
  let busyDuringRefresh = null
  const ctx = {
    notices,
    get refreshCalls() { return refreshCalls },
    get busyDuringRefresh() { return busyDuringRefresh },
    currentId: () => 9,
    wifiSsid: (x) => (typeof x === 'string' ? x : x?.ssid || ''),
    isCurrentWifi: () => false,
    wifiStillPresent: (list, ssid) =>
      (list || []).some(item => String(item).toLowerCase() === String(ssid).toLowerCase()),
    busy: { wifi: false },
    deviceDetail: { value: { device: { id: 9, instance_id: 'inst-1' }, wifilist: ['CorpWiFi'] } },
    detailSeq: 1,
    dialog: { confirm: async () => true },
    setNotice(msg, type) { notices.push({ msg, type }) },
    errText(e, fallback) { return e?.response?.data?.detail || fallback },
    _data(v) { return v },
    async deleteWifi() {
      if (deleteError) throw deleteError
      return { ok: true }
    },
    async refreshWifi() {
      refreshCalls++
      busyDuringRefresh = ctx.busy.wifi
      if (rereadOk) ctx.deviceDetail.value.wifilist = afterList
      return rereadOk
    }
  }
  loadSlice(ctx, 'composables/useDetail.js', 'async function deleteWifiAction(', 'async function restartDeviceAction(')
  return ctx
}

test('deleteWifiAction continues to refreshWifi on 502 unconfirmed/unknown', async () => {
  const err502 = {
    response: {
      status: 502,
      data: { ok: false, status: 'unconfirmed', unconfirmed: true, detail: '删除后回读仍存在该 SSID，结果未确认' }
    }
  }
  const ctx = makeWifiCtx({ deleteError: err502, rereadOk: true, afterList: ['CorpWiFi'] })
  await ctx.deleteWifiAction('CorpWiFi')
  assert.equal(ctx.refreshCalls, 1)
  assert.equal(ctx.busyDuringRefresh, false)
  assert.equal(ctx.busy.wifi, false)
  assert.equal(ctx.notices[0].type, 'warn')
  assert.equal(ctx.notices[1].type, 'warn')
  assert.match(ctx.notices[1].msg, /删除未确认/)

  // unknown 状态且回读发现已不在列表中：先 warn，再回读确认 ok
  const errUnknown = {
    response: {
      status: 502,
      data: { ok: false, status: 'unknown', detail: '设备响应超时，结果未知' }
    }
  }
  const ctx2 = makeWifiCtx({ deleteError: errUnknown, rereadOk: true, afterList: [] })
  await ctx2.deleteWifiAction('CorpWiFi')
  assert.equal(ctx2.refreshCalls, 1)
  assert.equal(ctx2.notices[0].type, 'warn')
  assert.equal(ctx2.notices[1].type, 'ok')
})

test('deleteWifiAction stops without refreshWifi on regular errors', async () => {
  const err500 = {
    response: {
      status: 500,
      data: { ok: false, status: 'failed', detail: '设备拒绝删除' }
    }
  }
  const ctx = makeWifiCtx({ deleteError: err500 })
  await ctx.deleteWifiAction('CorpWiFi')
  assert.equal(ctx.refreshCalls, 0)
  assert.equal(ctx.busy.wifi, false)
  assert.deepEqual(ctx.notices, [{ msg: '设备拒绝删除', type: 'err' }])
})

test('auth restore() ignores stale checkAuth results after login or logout', async () => {
  const src = readFileSync(new URL('../src/stores/auth.js', import.meta.url), 'utf8')
  const start = src.indexOf('let authSeq = 0')
  assert.ok(start >= 0, 'authSeq missing in stores/auth.js')

  let pendingResolve = null
  let checkCount = 0
  const notice = { set() {}, clear() {} }
  const ctx = {
    defineStore: (_id, factory) => factory,
    ref: (v) => ({ value: v }),
    computed: (fn) => ({ get value() { return fn() } }),
    errText: (_e, fb) => fb,
    requireOk: (d) => d,
    unwrap: (d) => d,
    advanceSessionGeneration() {},
    setCsrfCookieName() {},
    hasPendingLogout: () => false,
    pendingLogoutMarker: () => null,
    validSessionGeneration: () => false,
    setPendingLogout() {},
    checkAuth: () => ++checkCount === 2
      ? Promise.resolve({ ok: true, username: 'admin' })
      : new Promise(resolve => { pendingResolve = resolve }),
    clearStoredAuth() {},
    loginApi: async (password) => { assert.equal(password, 'secret'); return { ok: true, username: 'admin' } },
    logoutApi: async () => ({ ok: true }),
    useDevicesStore: () => ({ reset() {} }),
    useScanStore: () => ({ reset() {} }),
    useDialogStore: () => ({ reset() {} }),
    useNoticeStore: () => notice,
    runSessionResets() {}
  }
  // 去掉 export 关键字在沙箱内执行
  const body = src.slice(start).replace('export const useAuthStore =', 'var useAuthStore =')
  runInNewContext(body, ctx)

  // 场景1：restore 在途期间 login 成功，晚到的 401 不得抹掉刚登录的会话
  const store1 = ctx.useAuthStore()
  const p1 = store1.restore()
  const resolve1 = pendingResolve
  assert.equal(await store1.login('secret'), true)
  assert.equal(store1.status.value, 'authed')
  resolve1({ ok: false, unauthorized: true })
  assert.equal(await p1, true)
  assert.equal(store1.status.value, 'authed')

  // 场景2：restore 在途期间 logout，晚到的 200 不得重新置 authed
  const store2 = ctx.useAuthStore()
  const p2 = store2.restore()
  const resolve2 = pendingResolve
  await store2.logout(false)
  assert.equal(store2.status.value, 'guest')
  resolve2({ ok: true, username: 'admin' })
  assert.equal(await p2, false)
  assert.equal(store2.status.value, 'guest')
})

test('_readCookie tolerates malformed percent sequences without throwing URIError', () => {
  const ctx = {
    document: { cookie: 'other=1; board_mgr_csrf=abc%ZZ123; tail=2' }
  }
  loadSlice(ctx, 'api/client.js', 'function _readCookie(', 'const _CSRF_SAFE_METHODS')
  assert.equal(ctx._readCookie('board_mgr_csrf'), 'abc%ZZ123')

  ctx.document.cookie = 'board_mgr_csrf=ok%20val'
  assert.equal(ctx._readCookie('board_mgr_csrf'), 'ok val')

  ctx.document.cookie = 'other=1'
  assert.equal(ctx._readCookie('board_mgr_csrf'), '')
})


test('WiFi delete not_dispatched refreshes but must not report success', async () => {
  const ctx = makeWifiCtx({
    deleteError: {response:{status:502,data:{ok:false,unconfirmed:true,not_dispatched:true,detail:'操作未下发'}}},
    rereadOk:true, afterList:[]
  })
  await ctx.deleteWifiAction('CorpWiFi')
  assert.equal(ctx.refreshCalls, 1)
  assert.equal(ctx.notices.at(-1).type,'warn')
  assert.match(ctx.notices.at(-1).msg,/未下发/)
})
