import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { OTA_AUTO_RECHECK_MS, canUpgrade } from '../src/utils/ota555.js'

const read = p => readFileSync(new URL(p, import.meta.url), 'utf8')

test('OTA 自动复查延迟固定为 30 秒且导出', () => {
  assert.equal(OTA_AUTO_RECHECK_MS, 30000)
})

test('升级后自动复查在 useOta 内串联：清除定时器、调度、条件触发', () => {
  const src = read('../src/composables/useOta.js')
  assert.match(src, /clearOtaAutoRecheck\(\)/)
  assert.match(src, /function scheduleOtaAutoRecheck\(\)/)
  assert.match(src, /_autoRecheckTimer = setTimeout\(/)
  assert.match(src, /if \(!showOtaModal\.value \|\| otaChecking\.value \|\| otaUpgrading\.value\) return/)
  assert.match(src, /const willRecheck = results\.some\(r => \(r\.ok && r\.status === 'upgraded'\) \|\| isPending\(r\)\)/)
  assert.match(src, /if \(willRecheck\) scheduleOtaAutoRecheck\(\)/)
  // 关闭弹窗与会话重置必须清理定时器
  assert.match(src, /function closeOtaModal\(\)[\s\S]{0,200}clearOtaAutoRecheck\(\)/)
  assert.match(src, /export function resetOtaSession\(\)[\s\S]{0,120}clearOtaAutoRecheck\(\)/)
})

test('已升级/最新状态不可再次升级（避免自动复查后重复下发）', () => {
  assert.equal(canUpgrade({ ok: true, hasUpdate: false, status: 'latest', currentVer: '1.1', newVer: '1.1' }), false)
  assert.equal(canUpgrade({ ok: true, hasUpdate: true, status: 'update_available', currentVer: '1.0', newVer: '1.1' }), true)
})
