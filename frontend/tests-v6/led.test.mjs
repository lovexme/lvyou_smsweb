import { test } from 'node:test'
import assert from 'node:assert/strict'
import { ledSchedule, describe } from '../src/components/useLedSchedule.js'

function setup(confirm, mismatch = false, instance = 'unit') {
  const calls = []
  const data = { ok: true, instance_id: 'unit', start: '22:30', end: '07:00' }
  const api = {
    async get(url) { calls.push(url); return { data } },
    async post(url, payload) {
      calls.push([url, payload])
      return { data: mismatch ? data : { ok: true, instance_id: 'unit', ...payload } }
    }
  }
  return { ...ledSchedule({ id: 13, instance_id: instance }, api, confirm, () => 'error'), calls }
}

test('LED requires explicit read, valid changes, confirmation and matching readback', async () => {
  const s = setup(() => true)
  assert.equal(s.calls.length, 0)
  await s.request()
  assert.equal(s.canSave.value, false)
  assert.match(describe(s.state), /次日/)
  s.state.start = '24:00'
  await s.request(true)
  assert.equal(s.calls.length, 1)
  s.state.start = s.state.end = '00:00'
  assert.match(describe(s.state), /1 分钟/)
  await Promise.all([s.request(true), s.request(true)])
  assert.deepEqual(s.calls, ['/api/devices/13/led', ['/api/devices/13/led', { start:'00:00', end:'00:00', confirm:true, expected:{instance_id:'unit', start:'22:30', end:'07:00'} }]])
  assert.equal(s.state.current.start, '00:00')
})

test('LED cancels on close or rejection and blocks retry after mismatch', async () => {
  for (const action of ['close', 'reject', 'mismatch']) {
    const s = setup(() => action !== 'reject', true)
    await s.request()
    s.state.start = '09:00'
    const pending = s.request(true)
    if (action === 'close') s.close()
    await pending
    assert.equal(s.calls.length, action === 'mismatch' ? 2 : 1)
    if (action === 'mismatch') {
      assert.ok(s.state.error)
      assert.equal(s.state.current, null)
    }
  }
})

test('LED refuses a read from a different registration of the same device id', async () => {
  const s = setup(() => true, false, 'replacement')
  await s.request()
  assert.match(s.state.error, /设备实例/)
  assert.equal(s.state.current, null)
  await s.request(true)
  assert.deepEqual(s.calls, ['/api/devices/13/led'])
})
