import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import test from 'node:test'

// Import the shipped store with a controlled transport and per-test browser.
async function fixture() {
  const source = await readFile(new URL('../src/stores/operations.js', import.meta.url), 'utf8')
  const calls = [], toasts = [], messages = [], preferences = new Map()
  class Notification {
    static permission = 'granted'
    static requestPermission = async () => 'granted'
    constructor(_, { body }) { messages.push(body) }
    close() {}
  }
  const browser = {
    document: { hidden: false }, window: { isSecureContext: true, Notification }, Notification,
    localStorage: {
      getItem: k => preferences.get(k), setItem: (k, v) => preferences.set(k, v),
      removeItem: k => preferences.delete(k)
    },
    api: { get: (_, options) => new Promise((resolve, reject) => calls.push({ ...options, resolve, reject })) },
    useNoticeStore: () => ({ set: body => toasts.push(body) })
  }
  globalThis.__opsFixture = browser
  const stub = `
const { api, window, Notification, localStorage, document, useNoticeStore } = globalThis.__opsFixture
const ref = value => ({ value })
const defineStore = (_, fn) => fn
`
  try {
    const code = stub + source.replace(/^import .*$/gm, '') + '\n// ' + Math.random()
    const mod = await import('data:text/javascript;base64,' + Buffer.from(code).toString('base64'))
    return { ...browser, store: mod.useOperationsStore(), calls, messages, toasts }
  } finally { delete globalThis.__opsFixture }
}

const data = (online, instance_id = 'first') => ({
  data: { ok: true, days: [], history: [], warnings: [], ts: 10, devices: [{ id: 1, name: 'A', online, instance_id }] }
})

test('跨页面监控共享基线，失败不报离线，替换设备不误报，登出丢弃旧结果', async () => {
  const { store, calls, toasts, messages, document } = await fixture()
  let pending = store.activate('admin', false)
  await store.poll()
  assert.equal(calls.length, 1)
  assert.deepEqual(calls[0].params, { status_only: true })
  calls[0].resolve(data(true))
  await pending
  pending = store.poll()
  calls[1].reject(Error('offline'))
  await pending
  assert.equal(toasts.length, 0)
  pending = store.activate('admin', true)
  assert.deepEqual(calls[2].params, {})
  calls[2].resolve(data(false))
  await pending
  assert.match(store.notice.value, /离线/)
  await store.toggleNotify()
  store.activate('admin', false)
  document.hidden = true
  pending = store.poll()
  calls[3].resolve(data(true))
  await pending
  assert.match(messages[0], /恢复在线/)
  pending = store.poll()
  calls[4].resolve(data(false, 'replacement'))
  await pending
  assert.equal(messages.length, 1)
  pending = store.poll()
  store.reset()
  assert.equal(calls[5].signal.aborted, true)
  calls[5].resolve(data(true, 'replacement'))
  await pending
  assert.equal(messages.length, 1)
  assert.equal(store.notice.value, '')
  assert.equal(store.report.value, null)
  store.activate('other', false)
  assert.equal(store.notify.value, false)
  assert.equal(calls.length, 6)
  store.activate('admin', false)
  assert.equal(store.notify.value, true)
  store.reset()
})

test('切换设备取消旧时间线，权限弹窗晚于登出返回时不启用通知', async () => {
  const { store, calls, Notification } = await fixture()
  const first = store.activate('admin', true)
  const second = store.selectDevice(5)
  assert.equal(calls[0].signal.aborted, true)
  assert.equal(calls[1].params.device_id, 5)
  calls[1].resolve(data(true))
  await second
  calls[0].resolve(data(false))
  await first
  assert.equal(store.report.value.devices[0].online, true)
  assert.equal(store.notice.value, '')
  let finish
  Notification.requestPermission = () => new Promise(resolve => { finish = resolve })
  const permission = store.toggleNotify()
  store.reset()
  finish('granted')
  await permission
  assert.equal(store.notify.value, false)
})
