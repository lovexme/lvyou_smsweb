import { test, before, after } from 'node:test'
import assert from 'node:assert/strict'
import { fileURLToPath } from 'node:url'
import { h } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { createServer } from 'vite'
import vue from '@vitejs/plugin-vue'

let server, Diagnostics
before(async () => {
  // Compile the real SFC in memory with no listener, proxy or live panel.
  server = await createServer({
    root: fileURLToPath(new URL('..', import.meta.url)),
    configFile: false,
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] }
  })
  Diagnostics = (await server.ssrLoadModule('/src/components/DeploymentDiagnostics.vue')).default
})
after(async () => server?.close())
const render = deployment => renderToString(h(Diagnostics, { deployment }))

test('older deployment payloads display declarations without inventing checks', async () => {
  const html = await render({ container: true, networkMode: 'host' })
  assert.match(html, /部署声明.*host/)
  assert.match(html, /容器管理面板为准/)
  assert.doesNotMatch(html, /网卡推测|自动扫描范围|数据库写入检查|升级备份/)
})

test('a suspected bridge with conflicting declaration shows IPv4 guidance', async () => {
  const html = await render({
    container: true, networkMode: 'host',
    network: {
      mode: 'likely_bridge', automatic: null, warning: '只有虚拟接口',
      interfaces: [{ name: 'eth0', address: '172.17.0.5', cidr: '172.17.0.0/16', virtual: true }],
      choices: []
    }
  })
  assert.match(html, /可能是 Bridge/)
  assert.match(html, /推测与声明不一致/)
  assert.match(html, /只有虚拟接口/)
  assert.match(html, /内网 IPv4/)
  assert.match(html, /虚拟接口/)
  assert.match(html, /172.17.0.5/)
})

test('multiple LAN interfaces show actual automatic selection and alternatives', async () => {
  const html = await render({
    container: true, networkMode: 'host',
    network: {
      mode: 'likely_host', automatic: '192.168.20.0/24',
      interfaces: [
        { name: 'eth0', address: '192.168.20.2', cidr: '192.168.20.0/24', virtual: false },
        { name: 'eth1', address: '10.0.0.5', cidr: '10.0.0.0/16', virtual: false }
      ],
      choices: [{ source: 'eth1', cidr: '10.0.0.0/24' }]
    },
    checks: { dbWritable: true, mount: 'detected', requireExistingDb: true, ipv6Listening: true,
      upgradeBackup: true, callbackHint: '请确认端口 18080' }
  })
  for (const text of ['可能是 Host', '192.168.20.0/24', '10.0.0.0/16', '10.0.0.0/24', 'eth0',
    'eth1', '必须有原数据库', '检测到本次升级备份', '未测试设备回连', '端口 18080', '设备扫描仅支持 IPv4']) {
    assert.ok(html.includes(text), text)
  }
  assert.doesNotMatch(html, /推测与声明不一致|已持久化/)
})

test('storage alerts stay visible and unknown checks never imply success', async () => {
  const html = await render({
    checks: { dbWritable: false, mount: 'unconfirmed', requireExistingDb: false,
      ipv6Listening: null, upgradeBackup: null, callbackHint: '<em>untrusted</em>' }
  })
  assert.match(html, /未确认数据目录挂载/)
  assert.match(html, /写入检查未通过/)
  assert.match(html, /允许创建新数据库/)
  assert.doesNotMatch(html, /写入检查通过|升级备份|IPv6 监听|<em>/)
})
