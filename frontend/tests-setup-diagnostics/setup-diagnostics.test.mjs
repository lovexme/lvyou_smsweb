import { test, before, after } from 'node:test'
import assert from 'node:assert/strict'
import { fileURLToPath } from 'node:url'
import { h } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { createServer } from 'vite'
import vue from '@vitejs/plugin-vue'
import { diagnosticSummary, describeDeployment, healthDescription } from '../src/utils/setupDiagnostics.js'

let server, Diagnostics
before(async () => {
  server = await createServer({
    root: fileURLToPath(new URL('..', import.meta.url)),
    configFile: false,
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] }
  })
  Diagnostics = (await server.ssrLoadModule('/src/components/SetupDiagnostics.vue')).default
})
after(async () => server?.close())
const render = (deployment, busy = false) => renderToString(h(Diagnostics, { deployment, busy }))

const bridge = {
  container: true, networkMode: 'host', arch: 'x86_64', uptime_seconds: 36278, port: 18080,
  network: {
    mode: 'likely_bridge', automatic: null, warning: '示例 <unsafe>',
    interfaces: [{ name: 'veth-123', address: '172.17.0.5', cidr: '172.17.0.0/16', virtual: true }],
    choices: []
  },
  checks: { mount: 'unconfirmed', callbackHint: '内部提示', dbWritable: true, ipv6Listening: null }
}

test('bridge warnings distinguish declared and inferred modes and do not assume IPv6 status', async () => {
  const html = await render(bridge)
  for (const text of ['可能是 Bridge', '网卡推测与声明不一致', '内网 IPv4', '未确认数据目录挂载', '未选定',
    '隐藏虚拟接口', '172.17.0.5', '10 小时 4 分钟', '示例 &lt;unsafe&gt;', '未测试设备回连']) {
    assert.ok(html.includes(text), text)
  }
  assert.doesNotMatch(html, /<unsafe>|已开启|未开启|likely_bridge/)
})

test('diagnostic copy excludes private values, paths, free text and credentials', () => {
  const privateData = {
    ...bridge, arch: 'secret-id', password: 'hidden-credential',
    network: { ...bridge.network, automatic: '192.168.1.0/24', choices: [{ cidr: '192.168.1.0/24', source: 'enp-12' }] }
  }
  const summary = diagnosticSummary(privateData, 'v5.5.10')
  assert.match(summary, /v5\.5\.10/)
  assert.match(summary, /监听端口 18080/)
  assert.match(summary, /候选网段 1/)
  assert.match(summary, /可能是 Bridge/)
  assert.doesNotMatch(summary, /192\.168|172\.17|veth|enp-|secret-id|hidden-credential|内部提示|示例/)
  assert.doesNotMatch(diagnosticSummary(privateData, '/unsafe/path'), /unsafe/)
})

test('unknown fields remain unknown and failed storage never shows a ready banner', async () => {
  assert.equal(describeDeployment({}).db, '未知')
  assert.equal(describeDeployment({}).scan, '未知')
  assert.equal(describeDeployment({}).backup, '未知')
  assert.equal(describeDeployment({}).ipv6, '未知')
  const partial = await render({ container: true, networkMode: 'host' })
  assert.match(partial, /部分检测结果未知/)
  assert.doesNotMatch(partial, /数据库可写，扫描范围已选定|未检测到本次升级备份/)
  const failed = await render({ checks: { dbWritable: false } }, true)
  assert.match(failed, /请先修复存储问题/)
  assert.match(failed, /检测中/)
  assert.equal(failed.match(/<button[^>]*disabled/g)?.length, 2)
})

test('host mode displays verified range, storage state, labels and physical interface', async () => {
  const html = await render({
    ...bridge, network: {
      mode: 'likely_host', automatic: '192.168.31.0/24',
      choices: [{ cidr: '192.168.31.0/24', source: 'eth0' }],
      interfaces: [{ name: 'eth0', address: '192.168.31.20', cidr: '192.168.31.0/24', virtual: false }]
    },
    checks: { dbWritable: true, mount: 'detected', ipv6Listening: true, requireExistingDb: true, upgradeBackup: false }
  })
  for (const text of ['数据库可写，扫描范围已选定', '可能是 Host', '192.168.31.0/24', '192.168.31.20',
    '已检测到挂载', '设备扫描仅支持 IPv4', '启动时必须有原数据库', '未检测到本次升级备份', '复制摘要', '重新检测']) {
    assert.ok(html.includes(text), text)
  }
  assert.equal(html.match(/<details /g)?.length, 2)
  assert.doesNotMatch(html, /<details[^>]*open|网卡推测与声明不一致/)
})

test('structured application 503 is distinct from an upstream error', () => {
  assert.deepEqual(healthDescription({ status: 503, data: { status: 'degraded', db: 'error', version: '5.6.0' } }), {
    version: 'v5.6.0', status: '服务可达（数据库读取异常）'
  })
  assert.equal(healthDescription({ status: 503, data: '<html>Service Unavailable</html>' }), null)
  assert.equal(healthDescription({ status: 503, data: { status: 'degraded', db: 'error' } }), null)
  assert.equal(healthDescription({ status: 502, data: { status: 'degraded', db: 'error', version: '5.6.0' } }), null)
  assert.equal(healthDescription({ status: 200, data: { status: 'ok', db: 'ok', version: '5.6.0' } }).status, '在线（数据库可读）')
})

test('directory probe warning stays distinct from SQLite failure, and summary labels configured scope', async () => {
  const data = {
    ...bridge,
    network: {
      ...bridge.network, automatic: '192.168.50.0/24',
      choices: [{ cidr: '192.168.50.0/24', source: 'BMSCANCIDR' }]
    },
    checks: { ...bridge.checks, dbWritable: true, directoryWritable: false }
  }
  const html = await render(data)
  assert.match(html, /数据目录的临时文件探测未通过/)
  assert.match(html, /数据库写入检查<\/b>通过/)
  assert.doesNotMatch(html, /请先修复存储问题/)
  const summary = diagnosticSummary(data, '5.6.0')
  assert.match(summary, /指定扫描范围已选定/)
  assert.match(summary, /数据库写入检查 通过，目录文件探测 未通过/)
  assert.doesNotMatch(summary, /192\.168\.50|自动扫描范围/)
})
