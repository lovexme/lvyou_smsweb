import { after, before, test } from 'node:test'
import assert from 'node:assert/strict'
import { fileURLToPath } from 'node:url'
import { createSSRApp } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { createMemoryHistory, createRouter } from 'vue-router'
import { createServer } from 'vite'
import vue from '@vitejs/plugin-vue'

const pages = [
  ['/dashboard', '设备'], ['/numbers', '号码'], ['/inbox', '收件箱'],
  ['/events', '事件中心'], ['/push-setup', '推送接入'], ['/operations', '运维']
]
let server, Header
before(async () => {
  server = await createServer({
    root: fileURLToPath(new URL('..', import.meta.url)),
    configFile: false,
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] }
  })
  Header = (await server.ssrLoadModule('/src/components/AppHeader.vue')).default
})
after(async () => server?.close())

async function render(props, path = '/dashboard') {
  const router = createRouter({
    history: createMemoryHistory('/static/'),
    routes: pages.map(([path]) => ({ path, component: {} }))
  })
  await router.push(path)
  return renderToString(createSSRApp(Header, props).use(router))
}

test('all six routes have consistently ordered icon links with one current page', async () => {
  for (const [path] of pages) {
    const html = await render({ unreadTotal: 0 }, path)
    const links = html.match(/<a .*?<\/a>/gs)
    assert.equal(links.length, pages.length)
    const icons = new Set()
    for (const [index, link] of links.entries()) {
      const [to, label] = pages[index]
      assert.ok(link.includes('href="/static' + to + '"'))
      assert.ok(link.includes('>' + label + '<'))
      assert.ok(link.includes('header-nav-link'))
      assert.equal(link.includes('aria-current="page"'), path === to)
      assert.match(link, /<svg .*?aria-hidden="true"/)
      icons.add(link.match(/<path d="([^"]+)"/)[1])
    }
    assert.equal(icons.size, 6)
  }
})

test('visual badge is capped only in the inbox and the full count stays accessible', async () => {
  for (const count of [null, 0, -1, NaN]) {
    assert.doesNotMatch(await render({ unreadTotal: count }), /nav-badge|未读/)
  }
  for (const count of [1, 99, 100, 1024]) {
    const html = await render({ unreadTotal: count })
    assert.equal(html.match(/nav-badge/g).length, 1)
    assert.ok(html.includes('aria-label="收件箱，未读 ' + count + ' 条"'))
    assert.ok(html.includes('>' + (count > 99 ? '99+' : count) + '</span>'))
  }
})

test('optional actions and guarded cancel remain accessible when labels collapse', async () => {
  const hidden = await render({ showScan: false, showRefresh: false })
  assert.doesNotMatch(hidden, /scan-btn|refresh-btn/)
  assert.match(hidden, /aria-label="退出"/)
  const status = { status: 'running', cidr: '192.168.1.0\/24', probed: 25, total: 254, found: 2 }
  const running = await render({ scanning: true, loading: true, scanStatus: status })
  assert.match(running, /aria-label="取消扫描"/)
  assert.match(running, /aria-label="刷新中"/)
  assert.match(running, /25\/254.*发现 2 台/)
  const saving = await render({ scanning: true, scanStatus: { ...status, status: 'saving' } })
  assert.match(saving, /scan-btn" disabled aria-label="正在保存"/)
})
