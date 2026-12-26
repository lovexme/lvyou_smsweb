import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'
import { fetchVisiblePage } from '../src/utils/inbox54.js'

const source = readFileSync(new URL('../src/views/InboxView.vue', import.meta.url), 'utf8')
function inbox() {
  const ctx = {
    fetchVisiblePage, authStore: { status: 'authed' }, searchTimer: null,
    clearTimeout, errText: e => e.message, listInbox: async () => { throw Error('offline') }
  }
  for (const key of 'page pageSize pages items total loading error retryPage tab keyword unreadOnly readScope unreadCount retentionDays expandedId stale'.split(' ')) {
    ctx[key] = { value: null }
  }
  ctx.page.value = 1
  ctx.pageSize.value = 20
  ctx.tab.value = 'inbox'
  ctx.keyword.value = ''
  ctx.items.value = [{ id: 42 }]
  runInNewContext(source.slice(source.indexOf('let unreadRevision'), source.indexOf('function switchTab(')), ctx)
  return ctx
}

test('failed next page retains current rows and retries the requested page', async () => {
  const ctx = inbox()
  await ctx.reload(2)
  assert.equal(ctx.page.value, 1)
  assert.equal(ctx.items.value[0].id, 42)
  assert.equal(ctx.error.value, 'offline')
  assert.equal(ctx.retryPage.value, 2)
  assert.match(source, /reload\(retryPage \?\? page\)/)
  ctx.listInbox = async ({ page }) => ({ items: [{ id: 22 }], total: 21, pages: 2, page })
  await ctx.reload(ctx.retryPage.value)
  assert.equal(ctx.page.value, 2)
  assert.equal(ctx.items.value[0].id, 22)
  assert.equal(ctx.error.value, '')
  assert.equal(ctx.loading.value, false)
})

test('manual search consumes the debounce and starts at page one', async () => {
  const ctx = inbox()
  let cancelled
  ctx.searchTimer = 55
  ctx.clearTimeout = id => { cancelled = id }
  ctx.keyword.value = ' sample '
  const queries = []
  ctx.listInbox = async ({ page, q }) => {
    queries.push([page, q])
    return { items: [], total: 0, pages: 0 }
  }
  await ctx.reload(2)
  assert.equal(cancelled, 55)
  assert.equal(ctx.searchTimer, null)
  assert.deepEqual(queries, [[1, 'sample']])
})

test('keyboard navigation moves focus and activates the same inbox tab', () => {
  const ctx = inbox()
  const calls = []
  const tabs = [0, 1].map(i => ({ focus: () => calls.push('focus' + i), click: () => calls.push('click' + i) }))
  for (const key of ['ArrowRight', 'Home', 'Tab']) {
    ctx.moveTab({ key, preventDefault() {}, currentTarget: { querySelectorAll: () => tabs } })
  }
  assert.deepEqual(calls, ['focus1', 'click1', 'focus0', 'click0'])
})
