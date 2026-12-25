import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

const src = readFileSync(new URL('../src/views/EventsView.vue', import.meta.url), 'utf8')
const ref = value => ({ value })

function loadSwitchTab() {
  const start = src.indexOf('function switchTab(')
  const end = src.indexOf('function applyFilters(', start)
  assert.ok(start >= 0 && end > start, 'switchTab not found')
  const ctx = {
    tab: ref('events'),
    items: ref([{ id: 1, summary: 'old event' }]),
    total: ref(1),
    pages: ref(1),
    page: ref(3),
    errorText: ref('old error'),
    reloads: 0,
    reload() { ctx.reloads++ }
  }
  runInNewContext(src.slice(start, end), ctx)
  return ctx
}

test('EventsView switchTab clears old tab items before reload', () => {
  const ctx = loadSwitchTab()
  ctx.switchTab('calls')
  assert.equal(ctx.tab.value, 'calls')
  assert.equal(ctx.items.value.length, 0)
  assert.equal(ctx.total.value, 0)
  assert.equal(ctx.pages.value, 0)
  assert.equal(ctx.page.value, 1)
  assert.equal(ctx.errorText.value, '')
  assert.equal(ctx.reloads, 1)
})

test('EventsView switchTab to same tab is a no-op keeping list', () => {
  const ctx = loadSwitchTab()
  ctx.switchTab('events')
  assert.equal(ctx.items.value.length, 1)
  assert.equal(ctx.reloads, 0)
})
