import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

const GEN_A = 'a'.repeat(64)
const GEN_B = 'b'.repeat(64)
const source = path => readFileSync(new URL('../src/' + path, import.meta.url), 'utf8')
function execute(path, ctx) {
  runInNewContext(source(path).replace(/^import .*\n/gm, '').replace(/\bexport /g, ''), ctx)
}
function storage() {
  const records = new Map()
  return {
    getItem: key => records.get(key) ?? null,
    setItem: (key, value) => records.set(key, String(value)),
    removeItem: key => records.delete(key)
  }
}

function fixture(window = { localStorage: storage(), sessionStorage: storage() }) {
  const handlers = {}
  const notices = []
  const calls = []
  const ctx = {
    document: { cookie: 'board_mgr_csrf=wrong; csrf.+_fixture=right' },
    window, URL,
    trackBatches() {},
    axios: { create: () => ({
      get: async path => {
        calls.push(path)
        return { status: 200, data: ctx.me }
      },
      interceptors: {
        request: { use(fn, _fail, options) { handlers.request = fn; handlers.options = options } },
        response: { use(fn, fail) { handlers.response = fn; handlers.fail = fail } }
      }
    }) },
    me: { ok: true, username: 'admin', expiresIn: 7200, csrf_cookie_name: 'csrf.+_fixture', session_generation: GEN_A },
    defineStore: (_id, create) => create,
    ref: value => ({ value }),
    computed: fn => ({ get value() { return fn() } }),
    useDevicesStore: () => ({ reset() {} }),
    useScanStore: () => ({ reset() {} }),
    useDialogStore: () => ({ reset() {} }),
    useNoticeStore: () => ({
      set(message, kind) { notices.push({ message, kind }) },
      clear() {}
    }),
    runSessionResets() {},
    loginApi: async () => ({ ok: true, username: 'admin', session_generation: ctx.me.session_generation }),
    logoutApi: async () => ({ status: 200, data: { ok: true } })
  }
  execute('api/client.js', ctx)
  execute('api/auth.js', ctx)
  execute('stores/auth.js', ctx)
  const auth = runInNewContext('useAuthStore()', ctx)
  return { ctx, auth, handlers, notices, calls, window }
}

test('custom CSRF name comes from the verified session on both login and reload', async () => {
  const { auth, handlers } = fixture()
  assert.equal(await auth.login('my-password'), true)
  assert.equal(handlers.options.synchronous, true)
  const config = handlers.request({ method: 'post' })
  assert.equal(config.headers['X-CSRF-Token'], 'right')
  const other = fixture()
  assert.equal(await other.auth.restore(), true)
  assert.equal(other.handlers.request({ method: 'post' }).headers['X-CSRF-Token'], 'right')
  // Legacy JSON shape lacks cookie name; do not break the stock cookie.
  const legacy = fixture()
  delete legacy.ctx.me.csrf_cookie_name
  assert.equal(await legacy.auth.restore(), true)
  assert.equal(legacy.handlers.request({ method: 'post' }).headers['X-CSRF-Token'], 'wrong')
})

test('proxy fallback and malformed /me or login success responses stay unauthenticated', async () => {
  for (const data of ['<html>login</html>', {}, { ok: true }, { ok: false }, { ok: true, username: 'admin' }]) {
    const { ctx, auth } = fixture()
    ctx.me = data
    assert.equal(await auth.restore(), false)
    assert.equal(auth.status.value, 'unknown')
    assert.equal(await auth.login('my-password'), false)
    assert.equal(auth.status.value, 'guest')
  }
  for (const data of ['<html>login</html>', {}, { ok: false }]) {
    const { ctx, auth, calls } = fixture()
    ctx.loginApi = async () => data
    assert.equal(await auth.login('my-password'), false)
    assert.equal(calls.length, 0)
  }
})

test('stale 401 sent before re-login cannot revoke newly restored session', async () => {
  const { ctx, auth, handlers } = fixture()
  ctx.setUnauthorizedHandler(() => auth.handleUnauthorized())
  assert.equal(await auth.restore(), true)
  const previous = handlers.request({ method: 'get', url: '/api/devices' })
  assert.equal(await auth.logout(), true)
  assert.equal(await auth.login('my-password'), true)
  await assert.rejects(handlers.fail({ response: { status: 401 }, config: previous }))
  assert.equal(auth.status.value, 'authed')
  const current = handlers.request({ method: 'get', url: '/api/devices' })
  await assert.rejects(handlers.fail({ response: { status: 401 }, config: current }))
  assert.equal(auth.status.value, 'guest')
})

test('failed logout survives reload and only a verified retry or explicit login clears it', async () => {
  for (const result of [new Error('Network failure'), { status: 200, data: {} }, { status: 200, data: '<html>' }]) {
    const { ctx, auth, window, notices } = fixture()
    assert.equal(await auth.restore(), true)
    ctx.logoutApi = async () => {
      if (result instanceof Error) throw result
      return result
    }
    assert.equal(await auth.logout(true), false)
    assert.equal(auth.status.value, 'guest')
    assert.equal(notices.at(-1).kind, 'warn')
    assert.equal(window.localStorage.getItem('board_mgr_logout_pending'), GEN_A)
    const reload = fixture(window)
    assert.equal(await reload.auth.restore(true), false)
    assert.equal(reload.calls.length, 0)
    assert.equal(reload.auth.logoutPending.value, true)
    assert.equal(await reload.auth.logout(true, true), true)
    assert.equal(reload.handlers.request({ method: 'post' }).headers['X-CSRF-Token'], 'right')
    assert.equal(window.localStorage.getItem('board_mgr_logout_pending'), null)
  }
  const { auth, ctx, window } = fixture()
  assert.equal(await auth.restore(), true)
  ctx.logoutApi = async () => { throw new Error('Network failure') }
  assert.equal(await auth.logout(true), false)
  ctx.me.session_generation = GEN_B
  assert.equal(await auth.login('my-password'), true)
  assert.equal(window.localStorage.getItem('board_mgr_logout_pending'), null)
})

test('when browser storage is denied, startup fails closed but explicit login still works', async () => {
  const blocked = {
    getItem() { throw new Error('storage denied') },
    setItem() { throw new Error('storage denied') },
    removeItem() { throw new Error('storage denied') }
  }
  const { auth, ctx } = fixture({ localStorage: blocked, sessionStorage: blocked })
  assert.equal(await auth.restore(), false)
  assert.equal(auth.status.value, 'guest')
  assert.equal(await auth.login('my-password'), true)
  assert.equal(await auth.restore(), true)
  ctx.logoutApi = async () => { throw new Error('network') }
  assert.equal(await auth.logout(), false)
  assert.equal(await fixture({ localStorage: blocked, sessionStorage: blocked }).auth.restore(), false)
})

test('a failed logout cannot be replayed against a new shared browser session', async () => {
  const shared = storage()
  const aWindow = { localStorage: shared, sessionStorage: storage() }
  const a = fixture(aWindow)
  assert.equal(await a.auth.restore(), true)
  a.ctx.logoutApi = async () => { throw new Error('network') }
  assert.equal(await a.auth.logout(true), false)
  // Model the previous release's shadow value: shared storage is authoritative.
  aWindow.sessionStorage.setItem('board_mgr_logout_pending', '1')
  const b = fixture({ localStorage: shared, sessionStorage: storage() })
  b.ctx.me.session_generation = GEN_B
  assert.equal(await b.auth.login('new-pass'), true)
  assert.equal(shared.getItem('board_mgr_logout_pending'), null)
  let revoked = 0
  a.ctx.logoutApi = async () => { revoked++; return { ok: true } }
  a.auth.handleLogoutStorageChange()
  assert.equal(a.auth.logoutPending.value, false)
  assert.equal(await a.auth.logout(true, true), true)
  assert.equal(revoked, 0)
  const reload = fixture(aWindow)
  reload.ctx.me.session_generation = GEN_B
  assert.equal(await reload.auth.restore(), true)
  // If the fresh login was made by another browser/tab without storage sync,
  // the server-derived identifier still prevents touching the replacement.
  shared.setItem('board_mgr_logout_pending', GEN_A)
  const stale = fixture(aWindow)
  stale.ctx.me.session_generation = GEN_B
  stale.ctx.logoutApi = async () => { revoked++; return { ok: true } }
  assert.equal(await stale.auth.logout(true, true), true)
  assert.equal(revoked, 0)
  assert.equal(shared.getItem('board_mgr_logout_pending'), null)
})

test('server generation guard handles a new login after retry validation', async () => {
  const w = { localStorage: storage(), sessionStorage: storage() }
  w.localStorage.setItem('board_mgr_logout_pending', GEN_A)
  const { auth, ctx } = fixture(w)
  let attempted
  ctx.logoutApi = async generation => {
    attempted = generation
    throw { response: { status: 409 } }
  }
  assert.equal(await auth.logout(true, true), true)
  assert.equal(attempted, GEN_A)
  assert.equal(auth.logoutPending.value, false)
})

test('explicit setup adopts its verified session despite stale marker or denied storage', async () => {
  const blocked = {
    getItem() { throw new Error('storage denied') },
    setItem() { throw new Error('storage denied') },
    removeItem() { throw new Error('storage denied') }
  }
  for (const window of [{ localStorage: storage(), sessionStorage: storage() },
    { localStorage: blocked, sessionStorage: blocked }]) {
    try { window.localStorage.setItem('board_mgr_logout_pending', '1') } catch {}
    const { auth, ctx, calls } = fixture(window)
    assert.equal(await auth.restore(), false)
    assert.equal(calls.length, 0)
    ctx.me.session_generation = GEN_B
    assert.equal(await auth.adoptSetupSession({ ok: true, session_generation: GEN_B }), true)
    assert.equal(auth.status.value, 'authed')
    assert.equal(auth.logoutPending.value, false)
    assert.equal(calls.length, 1)
  }
  const { auth, ctx, calls } = fixture()
  assert.equal(await auth.adoptSetupSession({ ok: false }), false)
  assert.equal(calls.length, 0)
  ctx.me.session_generation = GEN_B
  assert.equal(await auth.adoptSetupSession({ ok: true, session_generation: GEN_A }), false)
  assert.notEqual(auth.status.value, 'authed')
})

test('unbound legacy marker never authorizes logout retry', async () => {
  const w = { localStorage: storage(), sessionStorage: storage() }
  w.localStorage.setItem('board_mgr_logout_pending', '1')
  const { auth, ctx, calls } = fixture(w)
  let revoked = 0
  ctx.logoutApi = async () => { revoked++; return { ok: true } }
  assert.equal(await auth.restore(), false)
  assert.equal(auth.canRetryLogout.value, false)
  assert.equal(await auth.logout(true, true), false)
  assert.equal(calls.length, 0)
  assert.equal(revoked, 0)
})

test('read-only shared storage falls back to writable session storage', async () => {
  const readOnly = { getItem: () => null, setItem() { throw new Error('read-only') }, removeItem() { throw new Error('read-only') } }
  const w = { localStorage: readOnly, sessionStorage: storage() }
  const a = fixture(w)
  assert.equal(await a.auth.restore(), true)
  a.ctx.logoutApi = async () => { throw new Error('network') }
  assert.equal(await a.auth.logout(true), false)
  assert.equal(w.sessionStorage.getItem('board_mgr_logout_pending'), GEN_A)
  const reload = fixture(w)
  assert.equal(await reload.auth.restore(), false)
  assert.equal(reload.auth.canRetryLogout.value, true)
  assert.equal(await reload.auth.logout(true, true), true)
  assert.equal(w.sessionStorage.getItem('board_mgr_logout_pending'), null)
})

test('forced restore of a different session generation invalidates old requests', async () => {
  const { ctx, auth, handlers } = fixture()
  ctx.setUnauthorizedHandler(() => auth.handleUnauthorized())
  assert.equal(await auth.restore(), true)
  const previous = handlers.request({ method: 'get', url: '/api/devices' })
  ctx.me.session_generation = GEN_B
  assert.equal(await auth.restore(true), true)
  await assert.rejects(handlers.fail({ response: { status: 401 }, config: previous }))
  assert.equal(auth.status.value, 'authed')
})

test('strict current-session verification requires fresh matching /me, not cached auth', async () => {
  const { auth, ctx, calls } = fixture()
  assert.equal(await auth.restore(), true)
  assert.equal(await auth.verifyCurrentSession(), true)
  assert.deepEqual(calls, ['/api/me','/api/me'])
  // Malformed/proxy response must fail closed, even while cached state is authed.
  ctx.me = '<html>proxy failure</html>'
  assert.equal(await auth.verifyCurrentSession(), false)
  assert.equal(auth.status.value, 'authed')
  const apiObj = runInNewContext('api',ctx)
  const originalGet = apiObj.get
  apiObj.get = async () => { throw new Error('offline') }
  assert.equal(await auth.verifyCurrentSession(), false)
  assert.equal(auth.status.value, 'authed')
  apiObj.get = originalGet
  ctx.me = { ok:true, username:'admin', expiresIn:7200, session_generation:GEN_B }
  assert.equal(await auth.verifyCurrentSession(), false)
  assert.equal(auth.status.value, 'guest')
})

test('current-session verification rejects stale proof received after logout', async () => {
  const { auth, ctx } = fixture()
  assert.equal(await auth.restore(), true)
  let release
  // Defer the real checkAuth's axios GET until after logout.
  const apiObj = runInNewContext('api',ctx)
  apiObj.get = () => new Promise(resolve=> { release=resolve })
  const proof = auth.verifyCurrentSession()
  assert.equal(await auth.logout(), true)
  release({ status:200, data: { ok:true, username:'admin', expiresIn:7200, session_generation:GEN_A } })
  assert.equal(await proof, false)
  assert.equal(auth.status.value,'guest')
})
