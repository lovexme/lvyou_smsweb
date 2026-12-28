import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

const source = path => readFileSync(new URL('../src/' + path, import.meta.url), 'utf8')

test('quick send modal reuses the shared messaging panel instead of a second implementation', () => {
  const code = source('components/QuickSendModal.vue')
  assert.match(code, /role="dialog" aria-modal="true" aria-label="快捷发送"/)
  assert.match(code, /v-modal-focus/)
  assert.match(code, /<MessagePanel/)
  assert.match(code, /useMessaging\(\)/)
  // 再次发送必须走确认框，不能直接重发
  assert.match(code, /dialogStore\.confirm\(/)
  assert.match(code, /verifyCurrentSession\(\)/)
  // 关闭按钮在 modal-close，Escape 由 modalFocus 触发它
  assert.match(code, /class="modal-close" aria-label="关闭"/)
  // 切页自动收起，避免与设备页面板同时出现
  assert.match(code, /watch\(\(\) => route\.fullPath/)
})

test('header exposes the quick send entry on non-dashboard pages only', () => {
  const code = source('components/AppHeader.vue')
  assert.match(code, /aria-label="快捷发送"/)
  assert.match(code, /from '\.\.\/utils\/quickSend'/)
  assert.match(code, /!\['\/', '\/dashboard'\]\.includes\(route\?\.path \?\? '\/'\)/)
  assert.match(source('App.vue'), /<QuickSendModal v-if="authStore\.authed" \/>/)
})

test('numbers table sends and dials with the exact SenderSelect value format', () => {
  const code = source('components/NumbersTable.vue')
  assert.match(code, /\[n\.deviceId, n\.slot, n\.number, n\.instance_id \?\? ''\]\.join\('\|'\)/)
  assert.match(code, /openQuickSend\(\{ mode: 'sms', sender: senderValue\(n\) \}\)/)
  assert.match(code, /openQuickSend\(\{ mode: 'dial', dialSender: senderValue\(n\) \}\)/)
  assert.match(code, /:disabled="!isNumberAvailable\(n\)"/)
  assert.match(code, /aria-label="'用此号码发送短信 ' \+ n\.number"/)
  assert.match(code, /aria-label="'用此号码拨号 ' \+ n\.number"/)
})

test('quick send state opens with prefill and clears on close', async () => {
  const { quickSendVisible, quickSendPrefill, openQuickSend, closeQuickSend } = await import('../src/utils/quickSend.js')
  assert.equal(quickSendVisible.value, false)
  openQuickSend({ mode: 'dial', dialSender: '7|1|13800000000|a' })
  assert.equal(quickSendVisible.value, true)
  assert.equal(quickSendPrefill.value.dialSender, '7|1|13800000000|a')
  closeQuickSend()
  assert.equal(quickSendVisible.value, false)
  assert.equal(quickSendPrefill.value, null)
})
