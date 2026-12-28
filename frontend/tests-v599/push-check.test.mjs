import test from 'node:test'
import assert from 'node:assert/strict'
import { pushDiagnostics } from '../src/utils/pushCheck.js'

const base = {
  enabled: true, secret_configured: true, endpoint: '/api/push/device',
  path_endpoint_template: '/api/push/device/{secret}', heartbeat_window_secs: 300,
  retention_days: 30, event_count: 12, inbox_unread: 2, last_received_ts: 1798460000
}

test('全部正常时检测通过并逐项通过', () => {
  const r = pushDiagnostics(base, 1798460100)
  assert.equal(r.ok, true)
  assert.equal(r.passed, r.total)
  assert.ok(r.checks.every(c => c.level === 'ok'))
})

test('密钥缺失/未启用判为未通过，最近接收超期判为注意', () => {
  const missing = pushDiagnostics({ ...base, secret_configured: false, last_received_ts: 0, event_count: 0, inbox_unread: 0 }, 1798460100)
  assert.equal(missing.ok, false)
  const level = key => missing.checks.find(c => c.key === key).level
  assert.equal(level('secret'), 'fail')
  assert.equal(level('recent'), 'warn')
  assert.equal(level('events'), 'warn')
  assert.equal(level('inbox'), 'warn')

  const stale = pushDiagnostics({ ...base, last_received_ts: 1798200000 }, 1798460100)
  assert.equal(stale.checks.find(c => c.key === 'recent').level, 'warn')
  assert.equal(stale.ok, true)
})

test('缺 endpoint/模板给出注意级提示，空状态不抛异常', () => {
  const r = pushDiagnostics({ enabled: false, secret_configured: false }, 1798460100)
  assert.equal(r.checks.find(c => c.key === 'endpoint').level, 'warn')
  assert.equal(r.checks.find(c => c.key === 'template').level, 'warn')
  assert.equal(r.ok, false)
  const empty = pushDiagnostics(null)
  assert.equal(empty.checks.length, 7)
  assert.equal(empty.passed, 0)
})
