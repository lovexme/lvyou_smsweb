import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { errText, ensureOk } from '../src/api/client.js'
import { confirmationError, passwordFeedback } from '../src/utils/setup.js'

const css = readFileSync(new URL('../src/styles/app.css', import.meta.url), 'utf8')
const palette = selector => Object.fromEntries(
  [...css.split(selector + ' {')[1].split('}')[0].matchAll(/--([a-z-]+): #(\w{6});/g)]
    .map(([, name, color]) => [name, color]))
function luminance(hex) {
  return hex.match(/../g).reduce((sum, channel, i) => {
    const c = parseInt(channel, 16) / 255
    return sum + [0.2126, 0.7152, 0.0722][i] * (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4)
  }, 0)
}
for (const theme of [':root', '.light-theme']) {
  test(theme + ' normal text and filled action labels have at least 4.5:1 contrast', () => {
    const colors = { ...palette(':root'), ...palette(theme) }
    function contrast(fg, bg) {
      const [low, high] = [colors[fg], colors[bg]].map(luminance).sort((a, b) => a - b)
      assert.ok((high + 0.05) / (low + 0.05) >= 4.5, fg + ' on ' + bg)
    }
    for (const fg of ['text-primary', 'text-secondary', 'text-muted', 'primary', 'warning', 'danger', 'success']) {
      for (const bg of ['bg-card', 'bg-dark', 'bg-input', 'bg-card-hover']) contrast(fg, bg)
    }
    for (const bg of ['action', 'action-danger', 'action-warning', 'primary-dark']) contrast('on-primary', bg)
  })
}

test('settings and setup reject placeholder passwords while preserving Unicode and spaces', () => {
  for (const input of ['CHANGE_ME', 'Your-Strong-Password', '<example>', '{{password}}', '${PASSWORD}']) {
    assert.ok(passwordFeedback(input).error)
  }
  assert.equal(passwordFeedback(' 🟢🟢🟢🟢🟢🟢 ').error, '')
  assert.ok(confirmationError(' password', 'password'))
  assert.equal(confirmationError(' password', ' password'), '')
})

test('error responses preserve details and HTTP status without rendering objects or HTML', () => {
  const failure = (status, data) => errText({ response: { status, data } }, '查询失败')
  assert.equal(failure(401, { detail: '当前口令错误' }), '当前口令错误')
  assert.equal(failure(422, { detail: [{ msg: '必填' }, { message: '过长' }, { msg: {} }] }), '必填；过长')
  assert.equal(failure(409, { detail: { message: '设备已改变' } }), '设备已改变')
  assert.equal(failure(502, '<html>proxy</html>'), '查询失败（HTTP 502）')
  assert.match(failure(429, {}), /频繁/)
  assert.match(errText({ code: 'ETIMEDOUT' }), /结果未确认/)
  assert.throws(() => ensureOk({ ok: false, error: '未保存' }), /未保存/)
})
