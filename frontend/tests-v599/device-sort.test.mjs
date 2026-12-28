import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

const source = path => readFileSync(new URL('../src/' + path, import.meta.url), 'utf8')

test('device grid pins devices locally and keeps them first regardless of sort mode', () => {
  const code = source('components/DeviceGrid.vue')
  assert.match(code, /const PIN_KEY = 'lvyou\.pinnedDevices'/)
  assert.match(code, /function togglePin\(d\)/)
  assert.match(code, /localStorage\.setItem\(PIN_KEY, JSON\.stringify\(pinnedIds\.value\)\)/)
  assert.match(code, /return \[\.\.\.list\.filter\(isPinned\), \.\.\.list\.filter\(d => !isPinned\(d\)\)\]/)
  assert.match(code, /v-for="d in sortedDevices"/)
  // 置顶按钮与置顶标记都在卡片内
  assert.match(code, /:aria-pressed="isPinned\(d\)" @click="togglePin\(d\)"/)
  assert.match(code, /class="card-status pinned"/)
})

test('dashboard offers sort modes and passes the choice to the grid', () => {
  const code = source('views/DashboardView.vue')
  assert.match(code, /aria-label="设备排序"/)
  for (const mode of ['default', 'online', 'signal', 'name']) {
    assert.match(code, new RegExp(`<option value="${mode}">`), mode)
  }
  assert.match(code, /:sort-mode="sortMode"/)
  assert.match(code, /localStorage\.setItem\(SORT_KEY, sortMode\.value\)/)
  // 排序只影响展示顺序，不改变筛选结果
  assert.match(code, /:devices="filteredDevices"/)
})
