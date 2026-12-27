import test from 'node:test'
import assert from 'node:assert/strict'
import { formatTs, localMinute } from '../src/utils/localTime.js'
import { validateAuditPage, validateBackupAction, validateRequestedPage } from '../src/utils/responseContracts.js'
import { fetchVisiblePage } from '../src/utils/inbox54.js'

test('minute selection includes the final second and uses the browser timezone', () => {
  const original = process.env.TZ
  try {
    for (const [zone, expected] of [['UTC', '2026-01-01 00:00:00'], ['Asia/Shanghai', '2026-01-01 08:00:00'], ['America/New_York', '2025-12-31 19:00:00']]) {
      process.env.TZ = zone
      const start = Date.UTC(2026, 0, 1) / 1000
      const minute = expected.slice(0, 16).replace(' ', 'T')
      assert.equal(formatTs(start), expected)
      assert.equal(localMinute(minute), start)
      assert.equal(localMinute(minute, true), start + 59)
    }
    assert.throws(() => localMinute('2026-03-08T02:15'))
    assert.throws(() => localMinute('2026-02-30T12:15'))
    assert.equal(localMinute(''), '')
    for (const value of [null, 0, -1, 'bad', 1e15]) assert.equal(formatTs(value), '-')
  } finally {
    if (original === undefined) delete process.env.TZ
    else process.env.TZ = original
  }
})

test('audit page rejects malformed rows and reloads the last remaining page', async () => {
  const row = { id: 7, ts: 42, user: 'demo', action: 'login', ip: '', detail: '', device_id: null }
  const params = { page: 2, page_size: 20 }
  const base = { ...params, pages: 1, total: 1, items: [] }
  const calls = []
  const result = await fetchVisiblePage(async q => {
    calls.push(q.page)
    return validateAuditPage({ ...base, page: q.page, items: q.page === 1 ? [row] : [] }, q)
  }, params, () => true)
  assert.deepEqual(calls, [2, 1])
  assert.equal(result.page, 1)
  assert.throws(() => validateAuditPage({ ...base, page: 1, items: [{}] }, { ...params, page: 1 }))
  for (const malformed of [{ page: 1 }, { page_size: 10 }, { pages: 2 }, { items: [row] }]) {
    assert.throws(() => validateRequestedPage({ ...base, ...malformed }, params))
  }
})

test('backup pages must progress backwards without duplicate or out-of-order versions', () => {
  const page = ids => ({ ok: true, confirmed: true, more: false,
    items: ids.map(id => ({ id, ts: 42, status: 'manual', kind: 'manual', restorable: true })) })
  assert.equal(validateBackupAction('list', page([8, 6]), 9).items.length, 2)
  for (const ids of [[9], [8, 8], [6, 8]]) assert.throws(() => validateBackupAction('list', page(ids), 9))
})
