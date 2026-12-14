// v5.2.1 D 路前端逻辑测试：
//   cd frontend && node --test "tests-v521/*.test.mjs"
// 覆盖 P1-13 短信文案映射、P1-14 会话清理注册表、P1-1 确认门
// 纯逻辑，及关键接线的静态断言（防回归删线）。
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'

import {
  enhancedForwardCanExecute,
  resetSmsSendState,
  smsErrorView,
  smsStatusView,
  withConfirm
} from '../src/utils/v521.js'
import { createSessionResetRegistry } from '../src/utils/sessionReset.js'
import { createSmsSendState, isUnknownSmsError, planSmsAttempt } from '../src/utils/v511.js'

const read = (rel) => readFileSync(new URL(rel, import.meta.url), 'utf8')

// ---------- P1-13 短信状态文案 ----------

test('P1-13 accepted 只报已受理，不报已发送/送达', () => {
  const v = smsStatusView({ ok: true, status: 'accepted' })
  assert.equal(v.outcome, 'success')
  assert.match(v.text, /已受理/)
  assert.doesNotMatch(v.text, /^短信已发送/)
  assert.doesNotMatch(v.text, /已送达/)
  assert.match(v.text, /尚未确认发送\/送达/)
})

test('P1-13 dispatched/sent/delivered 分开文案', () => {
  assert.match(smsStatusView({ status: 'dispatched' }).text, /已下发设备/)
  const sent = smsStatusView({ status: 'sent' })
  assert.match(sent.text, /已发送/)
  assert.match(sent.text, /等待送达确认/)
  assert.match(smsStatusView({ status: 'delivered' }).text, /已送达/)
  for (const s of ['dispatched', 'sent', 'delivered']) {
    assert.equal(smsStatusView({ status: s }).outcome, 'success')
  }
})

test('P1-13 failed 明确失败、unknown/pending 未确认', () => {
  const failed = smsStatusView({ ok: false, status: 'failed', detail: '无信号' })
  assert.equal(failed.outcome, 'failed')
  assert.equal(failed.tone, 'err')
  assert.match(failed.text, /明确失败：无信号/)
  assert.doesNotMatch(failed.text, /未确认/)
  for (const s of ['unknown', 'pending', 'unconfirmed']) {
    const v = smsStatusView({ status: s })
    assert.equal(v.outcome, 'unknown', s)
    assert.match(v.text, /未确认/)
  }
})

test('P1-13 无 status 旧响应：ok:true 只报未知，ok:false 明确失败', () => {
  const legacy = smsStatusView({ ok: true })
  assert.equal(legacy.outcome, 'unknown')
  assert.match(legacy.text, /结果未知/)
  assert.doesNotMatch(legacy.text, /^短信已发送|^短信已送达/)
  assert.equal(smsStatusView({ ok: false, detail: '拒绝' }).outcome, 'failed')
  assert.equal(smsStatusView(null).outcome, 'unknown')
  assert.equal(smsStatusView({ status: 'weird' }).outcome, 'unknown')
})

test('P1-13 deduplicated 标注防重复且保留真实状态文案', () => {
  const v = smsStatusView({ ok: true, status: 'accepted', deduplicated: true })
  assert.match(v.text, /已受理（防重复，未重复下发）/)
})

test('P1-13 catch 先读 body status：502+failed 不报未确认', () => {
  const e = { response: { status: 502, data: { status: 'failed', detail: '设备返回发送失败' } } }
  const v = smsErrorView(e)
  assert.equal(v.outcome, 'failed')
  assert.match(v.text, /明确失败：设备返回发送失败/)
  assert.doesNotMatch(v.text, /未确认/)
  assert.equal(isUnknownSmsError(e), false)
})

test('P1-13 catch body status=unknown 报未确认；无 body 按 HTTP/超时猜', () => {
  const unknown = smsErrorView({ response: { status: 502, data: { status: 'unknown' } } })
  assert.equal(unknown.outcome, 'unknown')
  assert.match(unknown.text, /未确认/)
  // 无 body status：5xx/超时/断网未确认，4xx 明确失败
  assert.equal(smsErrorView({ response: { status: 502, data: {} } }).outcome, 'unknown')
  assert.equal(smsErrorView({ code: 'ECONNABORTED', message: 'timeout' }).outcome, 'unknown')
  assert.equal(smsErrorView(new Error('Network Error')).outcome, 'unknown')
  const bad = smsErrorView({ response: { status: 400, data: { detail: '号码不合法' } } })
  assert.equal(bad.outcome, 'failed')
  assert.match(bad.text, /明确失败：号码不合法/)
  assert.equal(isUnknownSmsError({ response: { status: 502, data: { status: 'unknown' } } }), true)
  assert.equal(isUnknownSmsError({ response: { status: 502 } }), true)
})

// ---------- P1-1 确认门纯逻辑 ----------

test('P1-1 withConfirm 强制 confirm:true 且不改原对象', () => {
  const payload = { device_ids: [1, 2], confirm: false }
  const out = withConfirm(payload)
  assert.equal(out.confirm, true)
  assert.deepEqual(out.device_ids, [1, 2])
  assert.equal(payload.confirm, false)
})

test('P1-1 增强转发无 preview_id 不可执行', () => {
  assert.equal(enhancedForwardCanExecute({ preview: null }), false)
  assert.equal(enhancedForwardCanExecute({ preview: {} }), false)
  assert.equal(enhancedForwardCanExecute({ preview: { preview_id: '' } }), false)
  assert.equal(enhancedForwardCanExecute({ preview: { preview_id: '  ' } }), false)
  assert.equal(
    enhancedForwardCanExecute({ preview: { preview_id: 'p1' }, previewStale: true }),
    false
  )
  assert.equal(
    enhancedForwardCanExecute({ preview: { preview_id: 'p1' }, results: [{ id: 1 }] }),
    false
  )
  assert.equal(
    enhancedForwardCanExecute({ preview: { preview_id: 'p1' }, previewStale: false, results: [] }),
    true
  )
})

// ---------- P1-14 会话清理 ----------

test('P1-14 注册表：注册/注销/去重/单项抛错不阻塞其余', () => {
  const reg = createSessionResetRegistry()
  const calls = []
  const a = () => calls.push('a')
  const offB = reg.register(() => calls.push('b'))
  reg.register(a)
  reg.register(a) // 去重
  reg.register(() => { throw new Error('boom') })
  reg.register(() => calls.push('c'))
  assert.equal(reg.size, 4)
  const r = reg.runAll()
  assert.deepEqual(calls, ['b', 'a', 'c'])
  assert.equal(r.ran, 3)
  assert.equal(r.failed, 1)
  offB()
  assert.equal(reg.size, 3)
  assert.equal(reg.register('not-a-function') instanceof Function, true)
})

test('P1-14 resetSmsSendState 清未决指纹与成功锚点', () => {
  const state = createSmsSendState()
  planSmsAttempt(state, '1|1|13800000000|hi', 1000, () => 'req-1')
  state.lastSuccess = { fingerprint: 'x', firstClickedAt: 1 }
  assert.equal(Object.keys(state.pendingByFingerprint).length, 1)
  resetSmsSendState(state)
  assert.deepEqual(state.pendingByFingerprint, {})
  assert.equal(state.lastSuccess, null)
  resetSmsSendState(null) // 不抛
})

// ---------- 静态接线断言（防回归删线） ----------

test('P1-14 各状态持有方都注册了会话清理，auth 统一入口调用', () => {
  const holders = [
    '../src/composables/useConfigBatch.js',
    '../src/composables/useWifi.js',
    '../src/composables/useMessaging.js',
    '../src/composables/useDeviceActions.js',
    '../src/composables/useDetail.js',
    '../src/composables/useOta.js',
    '../src/composables/useLoading.js',
    '../src/utils/senderLabelCache.js',
    '../src/views/InboxView.vue',
    '../src/views/EventsView.vue',
    '../src/views/PushSetupView.vue',
    '../src/views/DashboardView.vue',
    '../src/views/SettingsView.vue',
    '../src/components/EnhancedForwardModal.vue',
    '../src/components/SenderSelect.vue',
    '../src/components/AppHeader.vue'
  ]
  for (const rel of holders) {
    assert.match(read(rel), /registerSessionReset\(/, rel)
  }
  const auth = read('../src/stores/auth.js')
  assert.match(auth, /runSessionResets\(\)/)
  assert.match(auth, /useScanStore\(\)\.reset\(\)/)
  assert.match(auth, /useDialogStore\(\)\.reset\(\)/)
  // 扫描 reset 必须停轮询（代次递增），不只是置 scanning=false
  assert.match(read('../src/stores/scan.js'), /function reset\(\) \{\s*_pollSeq\+\+/)
})

test('P1-1 三处 confirm 接线与增强转发 preview 门在位', () => {
  const endpoints = read('../src/api/endpoints.js')
  assert.match(endpoints, /'\/api\/devices\/batch\/delete',\s*withConfirm/)
  assert.match(endpoints, /'\/api\/devices\/batch\/sim', withConfirm/)
  assert.match(endpoints, /'\/api\/devices\/batch\/forward', withConfirm/)
  assert.match(endpoints, /batchEnhancedForwardDevices[\s\S]*?preview_id/)
  assert.match(read('../src/api/enhancedForward.js'), /必须先预览并带 preview_id/)
  const modal = read('../src/components/EnhancedForwardModal.vue')
  assert.match(modal, /enhancedForwardCanExecute/)
  assert.match(modal, /:disabled="busy \|\| !canExecute"/)
})

test('P1-15 Inbox/Events/PushSetup 导航一致（AppHeader+page-shell）', () => {
  for (const rel of ['../src/views/InboxView.vue', '../src/views/EventsView.vue', '../src/views/PushSetupView.vue']) {
    const src = read(rel)
    assert.match(src, /<div class="page-shell">/, rel)
    assert.match(src, /<AppHeader/, rel)
    assert.match(src, /@logout="handleLogout"/, rel)
  }
})

test('P1-16 unit 无 BMSTATIC 环境行；P1-17 env.example 口令为空值', () => {
  const unit = read('../../deploy/lvyou-smsweb.service')
  assert.doesNotMatch(unit, /^Environment=BMSTATIC=/m)
  const env = read('../../deploy/env.example')
  assert.match(env, /^BMUIPASS=$/m)
  assert.doesNotMatch(env, /^BMUIPASS=CHANGE_ME/m)
})

test('推送向导文案：优先 POST、GET 亦可、真机待核', () => {
  const src = read('../src/views/PushSetupView.vue')
  assert.match(src, /优先选 POST/)
  assert.match(src, /GET 形态/)
  assert.match(src, /待真机核对/)
})
