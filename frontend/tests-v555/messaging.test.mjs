import test from 'node:test'
import assert from 'node:assert/strict'
import {createSmsSendState, planSmsAttempt, markSmsOutcome} from '../src/utils/v511.js'
import {resetSmsSendState, smsErrorView} from '../src/utils/v521.js'
import {verifySender} from '../src/utils/senderCheck.js'

test('交替发送 A、B、A，分别按首次点击防重；会话清理不留历史', () => {
  const state = createSmsSendState()
  const submit = (key, at) => planSmsAttempt(state, key, at, () => String(at)).action
  assert.equal(submit('A', 0), 'send')
  markSmsOutcome(state, 'A', 'success', 10)
  assert.equal(submit('B', 1000), 'send')
  markSmsOutcome(state, 'B', 'success', 1010)
  assert.equal(submit('A', 2000), 'blocked')
  assert.equal(submit('A', 5000), 'send')
  assert.equal(submit('B', 5000), 'blocked')
  resetSmsSendState(state)
  assert.equal(submit('B', 5010), 'send')
})

test('同卡槽必须仍可用且号码一致；支持跨页和中途换卡', async () => {
  const sender = {deviceId: 3, slot: 1, number: '10086', instanceId: 'original'}
  const row = {...sender, instance_id:'original', available:true}
  const check = override => verifySender(sender, async ({page}) => ({
    pages: 2, items:[page === 1 ? {...row, deviceId: 2} : {...row,...override}]
  }), () => true)
  assert.equal(await check({}), true)
  assert.equal(await check({instance_id:'replacement'}), false)
  assert.equal(await check({instance_id:undefined}), false)
  assert.equal(await check({available:false}), false)
  assert.equal(await check({number:'10010'}), false)
  assert.equal(await check({slot:2}), false)
  let current = true
  assert.equal(await verifySender(sender, async () => {
    current = false
    return {items:[row]}
  }, () => current), false)
})

test('台账写入失败的 503 以未下发处理', () => {
  assert.equal(smsErrorView({response:{status:503, data:{status:'not_dispatched'}}}).outcome,'not_dispatched')
})
