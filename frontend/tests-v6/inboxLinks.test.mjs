import { test } from 'node:test'
import assert from 'node:assert/strict'
import { inboxTarget, recentPath, unreadPath } from '../src/utils/inboxLinks.js'

const parse = path => inboxTarget(Object.fromEntries(new URL(path, 'http://localhost').searchParams))

test('工作台未读入口直接筛选未读，普通收件箱不筛选', () => {
  assert.deepEqual(parse(unreadPath), { unread: true, messageId: null })
  assert.deepEqual(parse('/inbox'), { unread: false, messageId: null })
})

test('最近消息仅携带精确 ID，不混用可能隐藏消息的未读筛选', () => {
  assert.equal(recentPath(81), '/inbox?messageId=81')
  assert.deepEqual(parse(recentPath(81) + '&unread=1'), { messageId: 81, unread: false })
  for (const messageId of [null, '09', '1e2', '0', '-1', '9007199254740992', ['1', '2']]) {
    assert.equal(inboxTarget({ messageId }).messageId, null)
  }
  for (const id of ['10086', null, -1, 0, 3.5, Infinity, { peer: '10086' }]) {
    assert.equal(recentPath(id), '/inbox')
  }
})
