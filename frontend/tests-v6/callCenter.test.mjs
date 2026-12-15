import test from 'node:test'
import assert from 'node:assert/strict'
import { callbackNumber, callFilters, eventTab } from '../src/utils/callCenter.js'

test('callback accepts a complete peer from a finished call only', () => {
  assert.equal(callbackNumber({ state: 'ended', peer: ' +8613800000000 ' }), '+8613800000000')
  assert.equal(callbackNumber({ state: 'failed', peer: '10086' }), '10086')
  for (const peer of [null, 123456, '1234', '1234567891234567', '***', '10086#', '400-12345']) {
    assert.equal(callbackNumber({ state: 'ended', peer }), '')
  }
  for (const state of ['answered', 'dialing', 'ringing', 'unknown', null]) {
    assert.equal(callbackNumber({ state, peer: '10086' }), '')
  }
})

test('route accepts a single calls tab and presets map to supported call filters', () => {
  assert.equal(eventTab('calls'), 'calls')
  for (const key of [null, 'events', ['calls'], 'invalid']) assert.equal(eventTab(key), 'events')
  assert.deepEqual(callFilters.map(({ direction, state }) => [direction, state]),
    [['', ''], ['incoming', ''], ['outgoing', ''], ['', 'answered'], ['', 'failed']])
})
