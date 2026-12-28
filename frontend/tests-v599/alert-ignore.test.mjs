import test from 'node:test'
import assert from 'node:assert/strict'
import { emptySlotOnly, alertKey, ignoreAlert, restoreAlert, isIgnored, loadIgnoredEmptySlots, saveIgnoredEmptySlots } from '../src/utils/alertIgnore.js'

test('只有「未检测到卡」的告警可忽略，离线/信号弱不算', () => {
  assert.equal(emptySlotOnly(['SIM2 · 未检测到卡']), true)
  assert.equal(emptySlotOnly(['SIM1 · 未检测到卡', 'SIM2 · 未检测到卡']), true)
  assert.equal(emptySlotOnly(['SIM2 · 未检测到卡', 'SIM1 · 信号弱']), false)
  assert.equal(emptySlotOnly([]), false)
})

test('忽略与恢复按设备+问题串区分，不影响同类其他设备', () => {
  const a = { id: 1, issues: ['SIM2 · 未检测到卡'] }
  const b = { id: 2, issues: ['SIM2 · 未检测到卡'] }
  let map = ignoreAlert({}, a)
  assert.equal(isIgnored(map, a), true)
  assert.equal(isIgnored(map, b), false)
  assert.notEqual(alertKey(a), alertKey(b))
  map = restoreAlert(map, a)
  assert.equal(isIgnored(map, a), false)
})

test('忽略表持久化到 localStorage，坏数据回落空对象', () => {
  const data = new Map()
  const prev = globalThis.localStorage
  globalThis.localStorage = {
    getItem: k => data.has(k) ? data.get(k) : null,
    setItem: (k, v) => data.set(k, String(v))
  }
  try {
    saveIgnoredEmptySlots(ignoreAlert({}, { id: 7, issues: ['SIM1 · 未检测到卡'] }))
    assert.equal(Object.keys(loadIgnoredEmptySlots()).length, 1)
    data.set('lvyou.ignoredEmptySlotAlerts', 'not-json')
    assert.deepEqual(loadIgnoredEmptySlots(), {})
  } finally {
    if (prev === undefined) delete globalThis.localStorage
    else globalThis.localStorage = prev
  }
})
