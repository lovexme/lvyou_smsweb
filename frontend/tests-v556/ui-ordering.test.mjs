import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

function load(path, start, end, ctx) {
  const source = readFileSync(new URL(path, import.meta.url), 'utf8')
  const at = source.indexOf(start)
  runInNewContext(source.slice(at, source.indexOf(end, at)), ctx)
}
const ref = value => ({ value })

test('typing invalidates old selector pages before the debounce', () => {
  const calls = []
  let timer
  const ctx = {
    _seq: 4, _debounce: null, options: ref([1]), loading: ref(false), loaded: ref(true),
    error: ref(''), page: ref(2), pages: ref(3), total: ref(5), hiddenUnavailable: ref(1),
    isOpen: ref(true), hasMore: ref(true), clearTimeout() {},
    setTimeout(fn) { timer = fn; return 1 },
    fetchPage: (...args) => calls.push(args)
  }
  load('../src/components/SenderSelect.vue', 'function resetChoices()', 'async function toggle()', ctx)
  ctx.onKeywordInput()
  ctx.loadMore()
  assert.equal(ctx._seq, 5)
  assert.equal(ctx.options.value.length, 0)
  assert.equal(calls.length, 0)
  timer()
  assert.deepEqual(calls, [[1, false]])
})

test('rapid unread expansions serialize writes without dropping or repeating a row', async () => {
  const rows = [{ id: 1 }, { id: 2 }]
  const calls = []
  let release
  const ctx = {
    session: 1, queuedReads: new Set(), readQueue: Promise.resolve(), marking: ref(false),
    readScope: ref(null), confirming: ref(false),
    unreadRevision: 0, unreadCount: ref(2), tab: ref('inbox'), items: ref(rows), unreadOnly: ref(false),
    inFlight: false, page: ref(1), error: ref(''),
    markInboxRead(id) {
      calls.push(id)
      if (id === 1) return new Promise(resolve => { release = resolve })
      return Promise.resolve({ unread_count: 0 })
    }
  }
  load('../src/views/InboxView.vue', 'function updateRead(item)', 'async function toggleItem', ctx)
  ctx.updateRead(rows[0])
  const done = ctx.updateRead(rows[1])
  ctx.updateRead(rows[1])
  await Promise.resolve()
  assert.deepEqual(calls, [1])
  release({ unread_count: 1 })
  await done
  assert.deepEqual(calls, [1, 2])
  assert.equal(ctx.unreadCount.value, 0)
  assert.equal(ctx.marking.value, false)
  assert.ok(rows.every(row => row.is_read))
})

test('a failed unread write does not prevent the next queued row from being marked', async () => {
  const rows = [{ id: 1 }, { id: 2 }]
  let rejectFirst
  const ctx = {
    session: 1, queuedReads: new Set(), readQueue: Promise.resolve(), marking: ref(false),
    retryPage: ref(2), readScope: ref(null), confirming: ref(false),
    unreadRevision: 0, unreadCount: ref(2), tab: ref('inbox'), items: ref(rows),
    unreadOnly: ref(false), inFlight: false, page: ref(1), error: ref(''),
    errText: e => e.message,
    markInboxRead(id) {
      if (id === 1) return new Promise((_resolve, reject) => { rejectFirst = reject })
      return Promise.resolve({ unread_count: 1 })
    }
  }
  load('../src/views/InboxView.vue', 'function updateRead(item)', 'async function toggleItem', ctx)
  ctx.updateRead(rows[0])
  const done = ctx.updateRead(rows[1])
  await Promise.resolve()
  rejectFirst(Error('first update failed'))
  await done
  assert.equal(rows[0].is_read, undefined)
  assert.equal(ctx.retryPage.value, null)
  assert.equal(ctx.error.value, "first update failed")
  assert.equal(rows[1].is_read, true)
  assert.equal(ctx.unreadCount.value, 1)
  assert.equal(ctx.marking.value, false)
})

test('a pagination promise resolved after typing cannot populate the current selector', async () => {
  let release
  const ctx = {
    _seq: 4, _debounce: null, options: ref([1]), loading: ref(false), loaded: ref(true),
    error: ref(''), page: ref(1), pages: ref(3), total: ref(5), hiddenUnavailable: ref(0),
    isOpen: ref(true), hasMore: ref(true), keyword: ref('first'), PAGE_SIZE: 20,
    clearTimeout() {}, setTimeout() { return 1 },
    fetchNumbersPage() { return new Promise(resolve => { release = resolve }) }
  }
  load('../src/components/SenderSelect.vue', 'async function fetchPage(', 'async function toggle()', ctx)
  const old = ctx.fetchPage(2, true)
  ctx.keyword.value = 'second'
  ctx.onKeywordInput()
  release({ items: [{ id: 2 }], page: 2, pages: 3, total: 5 })
  await old
  assert.equal(ctx.options.value.length, 0)
  assert.equal(ctx.page.value, 1)
  assert.equal(ctx.loading.value, true)
})
