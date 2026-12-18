import test from 'node:test'
import assert from 'node:assert/strict'
import { probeSelection } from '../src/utils/batchProbe.js'

test('batch ping limits concurrency and accounts for failed and missing replies', async () => {
  let running = 0, peak = 0, progress = 0
  const result = await probeSelection([1,2,3,4,5,5,6], async id => {
    peak = Math.max(peak, ++running)
    await Promise.resolve()
    running--
    if (id === 2) throw Error()
    return { data: { ok: id !== 5 } }
  }, () => true, n => { progress = n })
  assert.equal(peak, 4)
  assert.equal(progress, 6)
  assert.deepEqual(result.failed.sort(), [2,5])
})
test('batch ping stops dispatch and UI updates after logout', async () => {
  let live = true, count = 0
  await probeSelection([1,2,3,4,5], async () => {
    count++
    live = false
  }, () => live, () => assert.fail())
  assert.equal(count, 1)
})
