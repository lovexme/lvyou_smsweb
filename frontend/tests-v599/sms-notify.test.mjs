import test from 'node:test'
import assert from 'node:assert/strict'
import {
  newSmsDelta, trackUnread, resetSmsNotifyBaseline, smsNotifyBody,
  loadSmsNotifyEnabled, saveSmsNotifyEnabled, showSmsNotification
} from '../src/utils/smsNotify.js'

test('首次基线不提示，未读数增加才算新短信，减少不算', () => {
  assert.equal(newSmsDelta(null, 3), 0)
  assert.equal(newSmsDelta(2, 3), 1)
  assert.equal(newSmsDelta(2, 2), 0)
  assert.equal(newSmsDelta(5, 2), 0)
  assert.equal(newSmsDelta(0, 4), 4)
  assert.equal(newSmsDelta(2, NaN), 0)
})

test('trackUnread 推进基线并跨次累加识别', () => {
  resetSmsNotifyBaseline()
  assert.equal(trackUnread(0), 0)
  assert.equal(trackUnread(2), 2)
  assert.equal(trackUnread(2), 0)
  assert.equal(trackUnread(5), 3)
  resetSmsNotifyBaseline()
  assert.equal(trackUnread(9), 0)
  assert.match(smsNotifyBody(2, 5), /收到 2 条新短信.*5 条未读/)
})

test('通知开关持久化，showSmsNotification 在无权限时不弹', () => {
  const data = new Map()
  const prev = globalThis.localStorage
  globalThis.localStorage = {
    getItem: k => data.has(k) ? data.get(k) : null,
    setItem: (k, v) => data.set(k, String(v)),
    removeItem: k => data.delete(k)
  }
  try {
    assert.equal(loadSmsNotifyEnabled(), false)
    saveSmsNotifyEnabled(true)
    assert.equal(loadSmsNotifyEnabled(), true)
    saveSmsNotifyEnabled(false)
    assert.equal(loadSmsNotifyEnabled(), false)
  } finally {
    if (prev === undefined) delete globalThis.localStorage
    else globalThis.localStorage = prev
  }
  const calls = []
  const PrevNotification = globalThis.Notification
  globalThis.Notification = class { static permission = 'denied'; constructor(...a) { calls.push(a) } }
  assert.equal(showSmsNotification(1, 2), false)
  globalThis.Notification.permission = 'granted'
  assert.equal(showSmsNotification(1, 2), true)
  assert.equal(calls.length, 1)
  if (PrevNotification === undefined) delete globalThis.Notification
  else globalThis.Notification = PrevNotification
})
