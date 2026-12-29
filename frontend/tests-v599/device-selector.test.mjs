import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

const store = readFileSync(new URL('../src/stores/devices.js', import.meta.url), 'utf8')
const view = readFileSync(new URL('../src/views/DashboardView.vue', import.meta.url), 'utf8')

test('设备选择器支持按筛选条件跨页选中，受 BATCH_MAX 限制', () => {
  assert.match(store, /async function selectFiltered\(\)/)
  assert.match(store, /if \(!selectionMatchesFilter\(\)\) return null/)
  assert.match(store, /pageSize: Math\.min\(BATCH_MAX, total\)/)
  assert.match(store, /const items = page\.items\.slice\(0, BATCH_MAX\)/)
  assert.match(store, /selectedInstances\.value = Object\.fromEntries\(items\.map\(d => \[d\.id, d\.instance_id\]\)\)/)
  assert.match(store, /truncated: total > ids\.length/)
  assert.match(store, /\n\s+selectFiltered,/)
})

test('设备页提供「选择筛选结果」入口并提示截断', () => {
  assert.match(view, /选择筛选结果（\{\{ devicesStore\.devicesTotal \}\} 台）/)
  assert.match(view, /devicesStore\.devicesTotal > filteredDevices\.length/)
  assert.match(view, /devicesStore\.selectFiltered\(\)/)
  assert.match(view, /超过单次批量上限 \$\{BATCH_MAX\} 台，已选择前 \$\{result\.selected\} 台/)
})
