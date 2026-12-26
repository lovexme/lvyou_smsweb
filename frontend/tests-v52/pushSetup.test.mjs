// v1.2 D 路：推送接入向导逻辑测试（沿用 tests-v511 的 node --test 方式）
//   cd frontend && node --test "tests-v52/*.test.mjs"
import assert from 'node:assert/strict'
import { test } from 'node:test'

import {
  buildDevicePushUrl,
  buildPathSecretUrl,
  countText,
  formatTs,
  heartbeatText,
  isLikelyPrivateHost,
  normalizeHostInput,
  normalizePort,
  pushStatusView,
  retentionText
} from '../src/utils/pushSetup.js'

test('URL 拼接：IP+端口拼标准上报地址', () => {
  const r = buildDevicePushUrl({ host: '192.168.1.10', port: 8000 })
  assert.equal(r.ok, true)
  assert.equal(r.url, 'http://192.168.1.10:8000/api/push/device')
})

test('URL 拼接：粘贴整段 URL 只取 host:port，服务端 endpoint 优先', () => {
  const r = buildDevicePushUrl({
    host: 'http://nas.local:9000/static/dashboard',
    port: 9000,
    endpoint: '/api/push/device'
  })
  assert.equal(r.url, 'http://nas.local:9000/api/push/device')
  const custom = buildDevicePushUrl({ host: '10.0.0.2', port: '8080', endpoint: 'custom/push' })
  assert.equal(custom.url, 'http://10.0.0.2:8080/custom/push')
})

test('URL 拼接：host 内嵌端口、IPv6 加括号', () => {
  assert.equal(normalizeHostInput('192.168.1.10:8000').port, 8000)
  const v6 = buildDevicePushUrl({ host: '[fd00::2]', port: 8000 })
  assert.equal(v6.url, 'http://[fd00::2]:8000/api/push/device')
  const bare = buildDevicePushUrl({ host: 'fd00::2', port: 8000 })
  assert.equal(bare.url, 'http://[fd00::2]:8000/api/push/device')
})

test('URL 拼接：非法 host/port 明确报错不拼假地址', () => {
  assert.equal(buildDevicePushUrl({ host: '', port: 8000 }).ok, false)
  assert.equal(buildDevicePushUrl({ host: '999.1.1.1', port: 8000 }).ok, false)
  assert.equal(buildDevicePushUrl({ host: 'a b', port: 8000 }).ok, false)
  assert.equal(buildDevicePushUrl({ host: '192.168.1.10', port: 0 }).ok, false)
  assert.equal(buildDevicePushUrl({ host: '192.168.1.10', port: 65536 }).ok, false)
  assert.equal(buildDevicePushUrl({ host: '192.168.1.10', port: 'abc' }).ok, false)
  assert.equal(normalizePort('').ok, false)
})

test('路径 secret：只拼 <密钥> 占位，模板占位符全形态替换', () => {
  for (const tpl of [
    '/api/push/device/{secret}',
    '/api/push/device/<secret>',
    '/api/push/device/${secret}',
    '/api/push/device/:secret',
    '/api/push/device/SECRET'
  ]) {
    const r = buildPathSecretUrl({ host: '192.168.1.10', port: 8000, pathTemplate: tpl })
    assert.equal(r.url, 'http://192.168.1.10:8000/api/push/device/<密钥>', tpl)
  }
  const fallback = buildPathSecretUrl({ host: '192.168.1.10', port: 8000 })
  assert.equal(fallback.url, 'http://192.168.1.10:8000/api/push/<密钥>')
  const pasted = { host: 'http://192.168.1.10:18081/path?text=@other', port: 8000 }
  assert.equal(buildPathSecretUrl(pasted).url, 'http://192.168.1.10:18081/api/push/<密钥>')
  assert.equal(buildDevicePushUrl(pasted).url, 'http://192.168.1.10:18081/api/push/device')
})

test('内网判定：私网/回环/.local 为内网，公网 IP/域名警告', () => {
  for (const h of ['192.168.1.10', '10.0.0.2', '172.16.0.5', '127.0.0.1', 'localhost', 'nas.local', 'server', '[::1]', 'fd00::2']) {
    assert.equal(isLikelyPrivateHost(h), true, h)
  }
  for (const h of ['8.8.8.8', '172.32.0.1', 'example.com', 'push.example.org']) {
    assert.equal(isLikelyPrivateHost(h), false, h)
  }
})

test('状态文案：enabled/secret_configured 四组合不假成功', () => {
  assert.equal(pushStatusView({ enabled: true, secret_configured: true }).tone, 'ok')
  const noSecret = pushStatusView({ enabled: true, secret_configured: false })
  assert.equal(noSecret.tone, 'err')
  assert.match(noSecret.detail, /BMPUSHSECRET/)
  assert.equal(pushStatusView({ enabled: false, secret_configured: true }).tone, 'warn')
  const off = pushStatusView({ enabled: false, secret_configured: false })
  assert.equal(off.tone, 'warn')
  assert.match(off.title, /未启用/)
  assert.equal(pushStatusView(null).tone, 'info')
})

test('状态字段格式化：时间/心跳/保留期/计数', () => {
  assert.equal(formatTs(0), '暂无（从未收到）')
  assert.equal(formatTs(null), '暂无（从未收到）')
  assert.match(formatTs(1765000000), /2025/)
  assert.equal(heartbeatText(300), '5 分钟（300 秒）')
  assert.equal(heartbeatText(110), '1 分 50 秒（110 秒）')
  assert.equal(heartbeatText(0), '以服务端配置为准')
  assert.equal(retentionText(30), '30 天')
  assert.equal(retentionText(undefined), '以服务端配置为准')
  assert.equal(countText(12), '12')
  assert.equal(countText(undefined), '-')
})
