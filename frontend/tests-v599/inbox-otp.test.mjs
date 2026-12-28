import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

const source = path => readFileSync(new URL('../src/' + path, import.meta.url), 'utf8')

test('inbox rows expose OTP copy and reply-with-same-card actions', () => {
  const code = source('views/InboxView.vue')
  assert.match(code, /@click="copyOtp\(item\)"/)
  assert.match(code, /@click="replyTo\(item\)"/)
  assert.match(code, /@click="updateRead\(item\)"/)
  // 回复走快捷发送弹窗，带原接收卡的 deviceId/slot/instance
  assert.match(code, /replyCard: \{ deviceId: item\.device_id, slot: item\.slot, instanceId: item\.instance_id \|\| '' \}/)
  assert.match(code, /openQuickSend\(\{\s*mode: 'sms',\s*toPhone: item\.peer/)
  // 验证码按钮用 aria-label 带出具体码值
  assert.match(code, /'复制验证码 ' \+ otpOf\(item\)/)
})

test('sent records can be re-opened in the quick send panel with phone, content and card', () => {
  const code = source('views/InboxView.vue')
  assert.match(code, /@click="editSent\(item\)"/)
  assert.match(code, /function editSent\(item\) \{/)
  assert.match(code, /toPhone: item\.phone \|\| ''/)
  assert.match(code, /content: item\.content \|\| ''/)
  assert.match(code, /replyCard: \{ deviceId: item\.device_id, slot: item\.slot, instanceId: item\.instance_id \|\| '' \}/)
})

test('quick send modal resolves the original receiving card by device, slot and instance', () => {
  const code = source('components/QuickSendModal.vue')
  assert.match(code, /fetchNumbersPage\(\{ pageSize: 500 \}\)/)
  assert.match(code, /n\.deviceId === card\.deviceId && n\.slot === card\.slot/)
  assert.match(code, /\(n\.instance_id \|\| ''\) === card\.instanceId/)
  assert.match(code, /未找到原接收卡/)
})

test('OTP extraction prefers keyword-adjacent codes and avoids amounts and years', async () => {
  const { extractOtp } = await import('../src/utils/otp.js')
  assert.equal(extractOtp('【某银行】您的验证码是 482913，5分钟内有效'), '482913')
  assert.equal(extractOtp('Your code is 123456'), '123456')
  assert.equal(extractOtp('验证码: 8842'), '8842')
  assert.equal(extractOtp('PIN 9900'), '9900')
  // 非验证码语境：金额、年份、手机号都不该被当验证码
  assert.equal(extractOtp('订单金额 1200 元，2024年发货'), '')
  assert.equal(extractOtp('电话 13800000001 已接单'), '')
  assert.equal(extractOtp(''), '')
  // 有登录/验证语境但无关键词时才退回独立数字
  assert.equal(extractOtp('您正在登录，编号 556677'), '556677')
})
