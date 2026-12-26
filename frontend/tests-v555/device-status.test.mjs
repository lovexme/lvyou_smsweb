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
const BATCH_MAX = 64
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

test('跨页勾选保留原设备身份，取消后重新勾选才接受新身份', async () => {
  const store = await fixture({})
  store.devices.value = [{ id: 1, instance_id: 'A' }]
  store.toggleSelect(1)
  store.devices.value = [{ id: 2, instance_id: 'B' }]
  store.toggleSelect(2)
  store.devices.value = [{ id: 1, instance_id: 'C' }]
  store.toggleSelect(2)
  assert.deepEqual(store.selectedInstances.value, { 1: 'A' })
  store.toggleSelect(1)
  store.toggleSelect(1)
  assert.deepEqual(store.selectedInstances.value, { 1: 'C' })
  store.reset()
  assert.deepEqual(store.selectedInstances.value, {})
})

test('号码轮询只查号码，失败保留时间及旧行，切页或登出后丢弃旧响应', async () => {
  let reads = 0, release
  const store = await fixture({
    devices: () => assert.fail('unexpected device read'),
    numbers: async params => {
      assert.equal(params.group, 'group')
      assert.equal(params.q, 'abc')
      reads++
      if (reads === 2) throw Error('offline')
      if (reads === 4) return new Promise(resolve => { release = resolve })
      return page(reads, true)
    }
  })
  store.groupFilter.value = 'group'
  store.searchText.value = '  abc  '
  assert.equal(await store.refreshNumberStatus(() => false), false)
  assert.equal(await store.refreshNumberStatus(), true)
  const ts = store.numbersUpdatedAt.value
  assert.equal(await store.refreshNumberStatus(), false)
  assert.equal(store.numbersStale.value, true)
  assert.equal(store.numbersUpdatedAt.value, ts)
  assert.equal(store.numbers.value[0].id, 1)
  assert.equal(await store.refreshNumberStatus(), true)
  assert.equal(store.numbersStale.value, false)
  const pending = store.refreshNumberStatus()
  assert.equal(await store.refreshNumberStatus(), false)
  store.reset()
  release(page(9, true))
  assert.equal(await pending, false)
  assert.deepEqual(store.numbers.value, [])
  assert.equal(store.numbersUpdatedAt.value, null)
})

test('device and number pagination commit only on success and keep cross-page selection visible', async () => {
  let fail = false
  const fetch = async ({ page: n }) => {
    if (fail && n === 2) throw Error('offline')
    return { ...page(n, true), page: n, pages: 2, total: 101, items: [{ id: n, instance_id: 'i' + n, ip: 'lan' + n }] }
  }
  const store = await fixture({ devices: fetch, numbers: fetch })
  await store.refresh()
  store.toggleSelect(1)
  fail = true
  await store.setDevicesPage(2)
  await store.setNumbersPage(2)
  assert.equal(store.devicesPage.value, 1)
  assert.equal(store.numbersPage.value, 1)
  assert.equal(store.devices.value[0].id, 1)
  assert.equal(store.numbers.value[0].id, 1)
  fail = false
  await store.setDevicesPage(2)
  await store.setNumbersPage(2)
  assert.equal(store.devicesPage.value, 2)
  assert.equal(store.numbersPage.value, 2)
  store.toggleSelect(2)
  assert.equal(store.selectedLabels.value[1], 'lan1')
  assert.deepEqual(store.selectedIds.value, [1, 2])
  store.keepVisibleSelection()
  assert.deepEqual(store.selectedIds.value, [2])
  assert.deepEqual(store.selectedInstances.value, { 2: 'i2' })
})
