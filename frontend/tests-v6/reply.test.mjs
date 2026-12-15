import { test } from 'node:test'
import assert from 'node:assert/strict'
import { makeReplyDraft, stageReplyDraft, takeReplyDraft } from '../src/utils/replyDraft.js'
import { runSessionResets } from '../src/utils/sessionReset.js'

const incoming = { peer: ' 10086 ', device_id: 8, slot: 2, devId: '42', content: '来信内容' }

test('回复使用真实的设备主键和卡槽，保留短号，不复制来信正文', () => {
  assert.deepEqual(makeReplyDraft('inbox', incoming), {
    kind: 'reply', phone: '10086', deviceId: 8, slot: 2, content: ''
  })
})

test('发送记录再编辑保留号码和正文，不复用原发送请求号', () => {
  const item = { ...incoming, phone: '+12025550100', content: ' 行 1\n行 2 ', request_key: 'old' }
  assert.deepEqual(makeReplyDraft('sent', item), {
    kind: 'edit', phone: item.phone, content: item.content, deviceId: 8, slot: 2
  })
})

test('号码不合法时拒绝预填，设备或卡槽缺失时不会误选其他卡', () => {
  for (const peer of [null, '', '未知号码', '12', '1,2,3,4,5', '1234567890123456']) {
    assert.equal(makeReplyDraft('inbox', { ...incoming, peer }), null)
  }
  for (const override of [{ device_id: null }, { device_id: 0 }, { slot: 3 }, { slot: null }]) {
    const draft = makeReplyDraft('inbox', { ...incoming, ...override })
    assert.equal(draft.deviceId, null)
    assert.equal(draft.slot, null)
    assert.equal(draft.phone, '10086')
  }
})

test('临时草稿一次消费，取消或退出即清空，迟到的取消不影响新草稿', () => {
  const draft = makeReplyDraft('inbox', incoming)
  const cancel = stageReplyDraft(draft)
  stageReplyDraft(draft)
  cancel()
  assert.deepEqual(takeReplyDraft(), draft)
  assert.equal(takeReplyDraft(), null)
  stageReplyDraft(draft)()
  assert.equal(takeReplyDraft(), null)
  stageReplyDraft(draft)
  runSessionResets()
  assert.equal(takeReplyDraft(), null)
})
