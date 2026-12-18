import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import test from 'node:test'

// Run the production store with controllable promises and no browser/network.
async function fixture({ devices, numbers, groups = async () => [] }) {
  const module = await readFile(new URL('../src/stores/devices.js', import.meta.url), 'utf8')
  const key = Symbol()
  globalThis[key] = { devices, numbers, groups }
  globalThis.__deviceStatusFixture = key
  const stub = `
const stubs = globalThis[globalThis.__deviceStatusFixture]
const defineStore = (_name, setup) => setup
const ref = value => ({ value })
const computed = get => ({ get value() { return get() } })
const watch = () => {}
const fetchDevicesPage = stubs.devices
const fetchNumbersPage = stubs.numbers
const fetchDeviceGroups = stubs.groups
const clampPage = (page, total, size) => Math.max(1, Math.min(page, Math.ceil(total / size)))
const useNoticeStore = () => ({ set() {} })
const apiErrorText = () => 'network error'
const displayName = () => ''
`
  try {
    const source = module.replace(/^import\b[\s\S]*?from '[^']*'\n/gm, '')
    const encoded = Buffer.from(stub + source + '\n// ' + Math.random()).toString('base64')
    return (await import('data:text/javascript;base64,' + encoded)).useDevicesStore()
  } finally {
    delete globalThis[key]
    delete globalThis.__deviceStatusFixture
  }
}

const page = (id, online) => ({
  items: [{ id, status: online ? 'online' : 'offline' }],
  total: 1, onlineCount: Number(online), offlineCount: Number(!online),
  page: 1, pageSize: 100, pages: 1
})
const tick = () => new Promise(resolve => setImmediate(resolve))

test('设备成功即时展示，号码请求挂起或失败不拦截设备刷新', async () => {
  let rejectNumbers
  const store = await fixture({
    devices: async () => page(1, true),
    numbers: () => new Promise((_resolve, reject) => { rejectNumbers = reject })
  })
  const reading = store.refresh()
  await tick()
  assert.equal(store.onlineCount.value, 1)
  assert.equal(store.devicesStale.value, false)
  rejectNumbers(Error('numbers unavailable'))
  assert.equal(await reading, true)
  assert.equal(store.devices.value[0].id, 1)
})

test('仅刷新设备状态时不请求号码，失败保留快照并提示过期，成功清除提示', async () => {
  let fail = false
  let numberReads = 0
  const store = await fixture({
    devices: async () => {
      if (fail) throw Error('device list unavailable')
      return page(7, true)
    },
    numbers: async () => { numberReads++; return page(8, false) }
  })
  await store.refresh()
  const lastGood = store.devicesUpdatedAt.value
  fail = true
  assert.equal(await store.refreshDeviceStatus(), false)
  assert.equal(store.devices.value[0].id, 7)
  assert.equal(store.devicesUpdatedAt.value, lastGood)
  assert.equal(store.devicesStale.value, true)
  fail = false
  assert.equal(await store.refreshDeviceStatus(), true)
  assert.equal(store.devicesStale.value, false)
  assert.equal(numberReads, 1)
})

test('可见页轮询不抢占前台刷新，旧响应不能覆盖新快照', async () => {
  let release
  let reads = 0
  const store = await fixture({
    devices: () => ++reads === 1
      ? new Promise(resolve => { release = resolve })
      : Promise.resolve(page(2, true)),
    numbers: async () => page(8, false)
  })
  const first = store.refresh()
  assert.equal(await store.refreshDeviceStatus(), false)
  assert.equal(await store.refresh(), true)
  release(page(1, false))
  assert.equal(await first, false)
  assert.equal(store.devices.value[0].id, 2)
  assert.equal(store.onlineCount.value, 1)
})

test('页面隐藏前不发请求，隐藏后的旧结果不再写回', async () => {
  let visible = false
  let reads = 0
  let release
  const store = await fixture({
    devices: () => { reads++; return new Promise(resolve => { release = resolve }) },
    numbers: async () => page(8, false)
  })
  assert.equal(await store.refreshDeviceStatus(() => visible), false)
  assert.equal(reads, 0)
  visible = true
  const request = store.refreshDeviceStatus(() => visible)
  visible = false
  release(page(1, false))
  assert.equal(await request, false)
  assert.equal(store.devicesUpdatedAt.value, null)
})
