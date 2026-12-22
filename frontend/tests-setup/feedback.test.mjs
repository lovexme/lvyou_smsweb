import { test } from 'node:test'
import assert from 'node:assert/strict'
import { passwordFeedback, portExample, setupRequiresCode, setupPayload, setupModeLabel } from '../src/utils/setup.js'

test('password feedback counts Unicode characters without trimming user data', () => {
  for (const s of ['', '        ', '短口令', '🔑'.repeat(7)]) assert.ok(passwordFeedback(s).error)
  for (const s of [' 123456 ', '🔑'.repeat(8), '绿邮首次启动验证']) {
    assert.equal(passwordFeedback(s).length, 8)
    assert.equal(passwordFeedback(s).error, '')
  }
  assert.equal(passwordFeedback('aaaaaaaaaaaaaaaa').strength, 1)
})
test('port configuration respects the actual listener and warns on ambiguous mode', () => {
  const bridge = { container: true, networkMode: 'bridge', port: 8000, network: { mode: 'likely_bridge' } }
  assert.equal(portExample(bridge, '18080')[0].value, '18080:8000')
  assert.equal(portExample({ container: false }, '8010')[0].value, 'SERVER_PORT=8010')
  assert.equal(portExample({ ...bridge, networkMode: 'host' }, '18080').length, 2)
  assert.equal(portExample({ ...bridge, networkMode: 'host', network: {} }, '8080')[0].value, 'SERVER_PORT=8080')
  for (const port of ['0', '65536', '-1', '8e3', '', '80.0']) assert.equal(portExample(bridge, port), null)
})

test('entry uses direct setup only for explicit server policy, retaining legacy code flow', () => {
  assert.equal(setupRequiresCode({ required: true, code_required: false }), false)
  for (const status of [undefined, {}, { code_required: true }, { code_required: null }, { code_required: 'false' }]) {
    assert.equal(setupRequiresCode(status), true)
  }
})
test('direct setup omits code while code setup retains both code and original password', () => {
  assert.deepEqual(setupPayload(undefined), {})
  assert.deepEqual(setupPayload('', ' secret '), { password: ' secret ' })
  assert.deepEqual(setupPayload('local-code'), { code: 'local-code' })
  assert.deepEqual(setupPayload('local-code', ' secret '), { code: 'local-code', password: ' secret ' })
})

test('effective setup mode is a display-only label, unknown legacy data is neutral', () => {
  assert.equal(setupModeLabel('open'), '开放首设')
  assert.equal(setupModeLabel('lan'), '内网保护首设')
  assert.equal(setupModeLabel('code'), '设置码保护首设')
  for (const mode of [null, undefined, '', 'bad', '__proto__']) assert.equal(setupModeLabel(mode), '')
  assert.equal(setupRequiresCode({mode:'lan',code_required:true}),true)
})
