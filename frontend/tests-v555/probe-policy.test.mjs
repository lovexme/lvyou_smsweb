import test from 'node:test'
import assert from 'node:assert/strict'
import { asProbePolicy, probeChoice, probeLoad, probeRoundRisk } from '../src/utils/probePolicy.js'

const policy = { minimum_interval_seconds: 300, offline_window_seconds: 2700 }

test('probe choice supports presets, custom minutes, disable and deployment', () => {
  assert.deepEqual(asProbePolicy('20', '', policy), { mode: 'custom', interval_seconds: 1200 })
  assert.deepEqual(asProbePolicy('custom', 7, policy), { mode: 'custom', interval_seconds: 420 })
  assert.deepEqual(asProbePolicy('off', '', policy), { mode: 'custom', interval_seconds: 0 })
  assert.deepEqual(asProbePolicy('deployment', '', policy), { mode: 'deployment' })
})

test('custom minutes are constrained by the load floor and offline window', () => {
  for (const value of [4, 5.5, 45, 46, '', '2e1']) assert.equal(asProbePolicy('custom', value, policy), null)
  assert.equal(asProbePolicy('custom', 5, policy).interval_seconds, 300)
  assert.equal(asProbePolicy('custom', 44, policy).interval_seconds, 2640)
})

test('load estimate and stored settings are not mistaken for one another', () => {
  assert.deepEqual(probeChoice({ saved_interval_seconds: null }), { mode: 'deployment', customMinutes: '' })
  assert.deepEqual(probeChoice({ saved_interval_seconds: 600, override_applied: true }), { mode: '10', customMinutes: '' })
  assert.deepEqual(probeChoice({ saved_interval_seconds: 600, override_applied: false }), { mode: 'custom', customMinutes: 10 })
  assert.equal(probeLoad(120, 2400), 180)
  assert.equal(probeLoad(120, 600), 720)
  assert.equal(probeLoad(120, 0), null)
})


test('measured probe overrun reports actual refresh cadence risk', () => {
  const current = {...policy,effective_interval_seconds:2400,last_round:{duration_ms:2400000}}
  assert.equal(probeRoundRisk(current).mayAppearOffline,true)
  assert.equal(probeRoundRisk({...current,last_round:{duration_ms:2399000}}).overrun,false)
  assert.equal(probeRoundRisk({...current,last_round:{duration_ms:2399000}}).mayAppearOffline,true)
  assert.equal(probeRoundRisk({...current,last_round:{duration_ms:299000}}),null)
  assert.equal(probeRoundRisk({...current,effective_interval_seconds:0}),null)
  assert.equal(probeRoundRisk({...current,offline_window_seconds:4801}).mayAppearOffline,false)
})
