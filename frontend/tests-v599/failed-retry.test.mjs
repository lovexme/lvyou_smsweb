import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'

const read = path => readFile(new URL('../src/' + path, import.meta.url), 'utf8')

test('FailedRetryBar 只收 ok===false 的行并回传失败 id', async () => {
  const src = await read('components/FailedRetryBar.vue')
  assert.match(src, /r\.ok === false/)
  assert.match(src, /emit\('retry', failedIds\)/)
  assert.match(src, /重选失败项/)
})

test('批量结果区都挂上了失败项重选入口', async () => {
  const dash = await read('views/DashboardView.vue')
  for (const list of ['restartResults', 'simResults', 'forwardResults']) {
    assert.ok(dash.includes(`<FailedRetryBar :results="${list}"`), list)
  }
  assert.match(dash, /@retry="retryWifiFailed"/)
  assert.match(dash, /@retry="retryOtaFailed"/)
  const wifi = await read('components/WifiModal.vue')
  assert.match(wifi, /FailedRetryBar :results="applyResults"/)
  const ota = await read('components/OtaModal.vue')
  assert.match(ota, /FailedRetryBar :results="results"/)
})

test('设备 store 提供 selectOnly 精确替换勾选', async () => {
  const store = await read('stores/devices.js')
  assert.match(store, /function selectOnly\(ids\)/)
  assert.match(store, /^\s*selectOnly,$/m)
})
