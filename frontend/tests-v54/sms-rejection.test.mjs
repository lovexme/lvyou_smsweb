import { test } from 'node:test'
import assert from 'node:assert/strict'
import { createSmsSendState, markSmsOutcome, planSmsAttempt, smsPendingOutcome } from '../src/utils/v511.js'
import { smsErrorView } from '../src/utils/v521.js'

test('明确下发前拒绝不会切换成查询，允许重新提交', () => {
  for (const status of [400, 404, 429]) {
    const state = createSmsSendState()
    planSmsAttempt(state, 'msg', 0, () => 'first')
    const view = smsErrorView({ response: { status, data: { status: 'not_dispatched', ok: false } } })
    assert.match(view.text, /未下发/)
    markSmsOutcome(state, 'msg', view.outcome, 1)
    assert.equal(smsPendingOutcome(state, 'msg'), null)
    const next = planSmsAttempt(state, 'msg', 2, () => 'second')
    assert.equal(next.reused, false)
    assert.equal(next.clientRequestId, 'second')
  }
})

test('主动重发被拒绝时保留原先未确认的请求', () => {
  const state = createSmsSendState()
  planSmsAttempt(state, 'msg', 0, () => 'first')
  markSmsOutcome(state, 'msg', 'unknown', 1)
  planSmsAttempt(state, 'msg', 2, () => 'again', { forceNew: true })
  markSmsOutcome(state, 'msg', 'not_dispatched', 3)
  assert.equal(smsPendingOutcome(state, 'msg'), 'unknown')
  const check = planSmsAttempt(state, 'msg', 4, () => 'other')
  assert.equal(check.reused, true)
  assert.equal(check.clientRequestId, 'first')
})

test('主动重发冲突只在服务端明确未下发时恢复原请求号', () => {
  for (const status of ['pending', 'unknown']) {
    for (const dispatched of [false, undefined, true]) {
      const state = createSmsSendState()
      planSmsAttempt(state, 'msg', 0, () => 'first')
      markSmsOutcome(state, 'msg', 'unknown', 1)
      planSmsAttempt(state, 'msg', 6000, () => 'again', { forceNew: true })
      const data = { status, ok: false, dispatched, deduplicated: true }
      const view = smsErrorView({ response: { status: 409, data } }, { resending: true })
      markSmsOutcome(state, 'msg', view.outcome, 6001)
      const check = planSmsAttempt(state, 'msg', 6002, () => 'other')
      assert.equal(check.reused, true)
      assert.equal(check.clientRequestId, dispatched === false ? 'first' : 'again')
    }
  }
})
