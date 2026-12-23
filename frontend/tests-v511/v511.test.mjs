// v5.1.1 前端逻辑测试（Node 内置 test runner，无重型框架）：
//   cd frontend && node --test "tests-v511/*.test.mjs"
// 覆盖短信请求号复用、分页夹紧、全选取消、状态文案映射，
// 以及转发未确认、无卡标记、WiFi 回读核对、OTA 阶段文案。
import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
  callStatusView,
  clampPage,
  countForwardResults,
  createSmsSendState,
  detailFields,
  forwardResultKind,
  forwardResultLabel,
  isNumberAvailable,
  isUnknownSmsError,
  markSmsOutcome,
  numberAvailabilityLabel,
  otaPhaseMessage,
  planSmsAttempt,
  planToggleSelectAll,
  smsFingerprint,
  smsPendingOutcome,
  wifiStillPresent
} from '../src/utils/v511.js'

const fp = smsFingerprint({ deviceId: 12, slot: 1, phone: '13800000000', content: 'hi' })
let seq = 0
const genId = () => 'req-' + ++seq

test('02 短信：结果不明原样重试复用同一请求号', () => {
  const state = createSmsSendState()
  const first = planSmsAttempt(state, fp, 1000, genId)
  assert.equal(first.action, 'send')
  assert.equal(first.reused, false)
  markSmsOutcome(state, fp, 'unknown', 2000)
  assert.equal(smsPendingOutcome(state, fp), 'unknown')
  const retry = planSmsAttempt(state, fp, 3000, genId)
  assert.equal(retry.action, 'send')
  assert.equal(retry.reused, true)
  assert.equal(retry.clientRequestId, first.clientRequestId)
  assert.equal(retry.firstClickedAt, 1000)
})

test('02 短信：内容改动换新号，改回原内容仍复用原号', () => {
  const state = createSmsSendState()
  const first = planSmsAttempt(state, fp, 0, genId)
  markSmsOutcome(state, fp, 'unknown', 100)
  const changed = smsFingerprint({ deviceId: 12, slot: 1, phone: '13800000000', content: 'hi2' })
  const second = planSmsAttempt(state, changed, 200, genId)
  assert.notEqual(second.clientRequestId, first.clientRequestId)
  const back = planSmsAttempt(state, fp, 300, genId)
  assert.equal(back.clientRequestId, first.clientRequestId)
  assert.equal(back.reused, true)
})

test('02 短信：明确再次发送(forceNew)才换新号', () => {
  const state = createSmsSendState()
  const first = planSmsAttempt(state, fp, 0, genId)
  markSmsOutcome(state, fp, 'unknown', 100)
  const again = planSmsAttempt(state, fp, 200, genId, { forceNew: true })
  assert.equal(again.reused, false)
  assert.notEqual(again.clientRequestId, first.clientRequestId)
})

test('02 短信：成功清状态，5s 拦截从首次点击起算', () => {
  const state = createSmsSendState()
  planSmsAttempt(state, fp, 0, genId) // 首次点击 t=0
  markSmsOutcome(state, fp, 'success', 4000) // 4s 后才收到成功
  assert.equal(smsPendingOutcome(state, fp), null)
  // t=4500 距首次点击 <5s：拦截
  assert.equal(planSmsAttempt(state, fp, 4500, genId).action, 'blocked')
  // t=5001 距首次点击已过 5s：放行（若从成功时刻起算会误拦到 9000）
  const ok = planSmsAttempt(state, fp, 5001, genId)
  assert.equal(ok.action, 'send')
  assert.equal(ok.reused, false)
})

test('02 短信：超时/断网/5xx 为结果不明，4xx 为明确失败', () => {
  assert.equal(isUnknownSmsError({ code: 'ECONNABORTED', message: 'timeout' }), true)
  assert.equal(isUnknownSmsError(new Error('Network Error')), true)
  assert.equal(isUnknownSmsError({ response: { status: 502 } }), true)
  assert.equal(isUnknownSmsError({ response: { status: 400 } }), false)
})

test('03 拨号/挂机状态文案映射', () => {
  assert.match(callStatusView({ status: 'accepted' }, 'dial').text, /已受理，等待确认/)
  const done = callStatusView({ status: 'completed' }, 'dial')
  assert.match(done.text, /执行完成/)
  assert.match(done.text, /不代表对方已接通/)
  assert.doesNotMatch(done.text, /^(?!.*不代表).*对方已接通/)
  assert.match(callStatusView({ status: 'failed', detail: '无信号' }, 'dial').text, /明确失败.*无信号/)
  assert.match(callStatusView({ status: 'unknown' }, 'hangup', '设备 #12 · SIM1').text, /结果未知.*设备 #12/)
  // 旧响应无 status：不报完成
  const legacy = callStatusView({ ok: true }, 'hangup')
  assert.equal(legacy.status, 'unknown')
  assert.doesNotMatch(legacy.text, /执行完成|已挂机/)
  assert.equal(callStatusView({ ok: false, detail: 'x' }, 'dial').status, 'failed')
  // device_type/device_code 透传展示
  assert.match(
    callStatusView({ status: 'accepted', device_type: 401, device_code: 0 }, 'dial').text,
    /type=401 code=0/
  )
})

test('04 转发未确认：两种契约读法且不计入成功', () => {
  assert.equal(forwardResultKind({ status: 'unconfirmed', ok: true }), 'unconfirmed')
  assert.equal(forwardResultKind({ ok: true, unconfirmed: true }), 'unconfirmed')
  assert.equal(forwardResultKind({ status: 'ok' }), 'ok')
  assert.equal(forwardResultKind({ ok: true }), 'ok')
  assert.equal(forwardResultKind({ status: 'failed' }), 'failed')
  assert.match(forwardResultLabel({ status: 'unconfirmed' }), /未确认/)
  const counts = countForwardResults([
    { status: 'ok' },
    { status: 'unconfirmed' },
    { ok: true, unconfirmed: true },
    { status: 'failed', error: 'x' }
  ])
  assert.deepEqual(counts, { ok: 1, unconfirmed: 2, failed: 1, total: 4 })
})

test('05 无卡号码：available=false 不可用，历史保留标记', () => {
  assert.equal(isNumberAvailable({ available: false, sim_status: 'NOSIM' }), false)
  assert.equal(isNumberAvailable({ available: true, sim_status: 'READY' }), true)
  assert.equal(isNumberAvailable({ sim_status: 'NOSIM' }), false) // 旧响应退回 sim_status
  assert.equal(isNumberAvailable({}), true) // 双缺不误杀
  assert.match(numberAvailabilityLabel({ available: false, sim_status: 'NOSIM' }), /无卡\/不可用/)
})

test('06 详情字段：型号/固件、PLMN/运营商分开，兼容嵌套与旧名', () => {
  const f = detailFields({
    current_wifi: 'mockwifi',
    signal: 80,
    firmware: 'X31v126',
    model: 'X31',
    plmn: '46000',
    operator: '中国移动',
    device: {}
  })
  assert.deepEqual(f, {
    model: 'X31',
    firmware: 'X31v126',
    currentWifi: 'mockwifi',
    signal: 80,
    plmn: '46000',
    operator: '中国移动'
  })
  const legacy = detailFields({ device: { wifiName: 'a', wifiDbm: 55, firmwareVersion: 'v1' } })
  assert.equal(legacy.currentWifi, 'a')
  assert.equal(legacy.firmware, 'v1')
  assert.equal(legacy.model, '-')
  assert.equal(legacy.plmn, '-')
})

test('07 删除 WiFi 回读：SSID 精确匹配，大小写与首尾空格均保留', () => {
  assert.equal(wifiStillPresent([{ ssid: 'Home' }, 'Office'], 'home'), false)
  assert.equal(wifiStillPresent([{ ssid: ' Home ' }], ' Home '), true)
  assert.equal(wifiStillPresent([{ ssid: ' Home ' }], 'Home'), false)
  assert.equal(wifiStillPresent(['Office'], 'Home'), false)
  assert.equal(wifiStillPresent([], 'Home'), false)
})

test('09 OTA：check 超时未发起升级，提交超时不宣称设备已收到', () => {
  assert.match(otaPhaseMessage('check-timeout', { launched: false }), /检查超时，未发起升级/)
  assert.doesNotMatch(otaPhaseMessage('check-timeout', { launched: false }), /重启/)
  assert.match(otaPhaseMessage('upgrade-unknown', { launched: true }), /无法确定设备是否收到/)
  assert.match(otaPhaseMessage('recheck-timeout', { launched: true }), /回读检查超时/)
  assert.match(otaPhaseMessage('checking'), /尚未发起升级/)
})

test('10 分页夹紧：101 台第 2 页删 1 台剩 100 回到第 1 页', () => {
  assert.equal(clampPage(2, 101, 100), 2)
  assert.equal(clampPage(2, 100, 100), 1)
  assert.equal(clampPage(5, 250, 100), 3)
  assert.equal(clampPage(3, 0, 100), 1)
  assert.equal(clampPage(1, 100, 100), 1)
})

test('容量全选：每页 100 上限 64，首点选满、再点取消已选', () => {
  const visible = Array.from({ length: 100 }, (_, i) => i + 1)
  const first = planToggleSelectAll([], visible, 64)
  assert.equal(first.action, 'select-visible')
  assert.equal(first.selectedIds.length, 64)
  assert.equal(first.skipped, 36)
  const second = planToggleSelectAll(first.selectedIds, visible, 64)
  assert.equal(second.action, 'deselect-visible')
  assert.equal(second.selectedIds.length, 0)
  assert.equal(second.removed, 64)
})

test('容量全选：本页全选可取消且不动其他页；达上限本页无已选不误清', () => {
  const visible = [1, 2, 3]
  const r = planToggleSelectAll([1, 2, 3, 99], visible, 64)
  assert.deepEqual(r.selectedIds, [99])
  const otherPageFull = Array.from({ length: 64 }, (_, i) => 1000 + i)
  const blocked = planToggleSelectAll(otherPageFull, visible, 64)
  assert.equal(blocked.action, 'blocked')
  assert.equal(blocked.selectedIds.length, 64)
  // 部分已选未达上限：补选至上限而非取消
  const partial = planToggleSelectAll([1], Array.from({ length: 100 }, (_, i) => i + 1), 64)
  assert.equal(partial.action, 'select-visible')
  assert.equal(partial.selectedIds.length, 64)
})


test('SMS 请求指纹区分设备实例与 SIM 号码', () => {
  const base = {deviceId: 1, slot: 1, phone: '10086', content: 'fixture', instanceId:'first', number:'123'}
  assert.notEqual(smsFingerprint(base), smsFingerprint({...base, instanceId:'second'}))
  assert.notEqual(smsFingerprint(base), smsFingerprint({...base, number:'456'}))
})
