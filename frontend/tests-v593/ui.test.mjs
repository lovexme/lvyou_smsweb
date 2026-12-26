import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createServer } from 'vite'
import { createSSRApp } from 'vue'
import { renderToString } from 'vue/server-renderer'

const source = file => readFileSync(new URL('../src/' + file, import.meta.url), 'utf8')

test('pagination locks every action during loading and unlocks after completion', async t => {
  const server = await createServer({ server: { middlewareMode: true, hmr: false, watch: null }, optimizeDeps: { noDiscovery: true } })
  t.after(() => server.close())
  const { default: Pagination } = await server.ssrLoadModule('/src/components/Pagination.vue')
  for (const [loading, page, disabled] of [[true, 2, 4], [false, 2, 0], [false, 1, 2], [false, 3, 2]]) {
    const html = await renderToString(createSSRApp(Pagination, { loading, page, pages: 3, total: 300 }))
    assert.equal(html.match(/<button/g)?.length, 4)
    assert.equal(html.match(/<button[^>]* disabled/g)?.length ?? 0, disabled)
  }
})

test('all paginated views supply the request state', () => {
  for (const name of ['Inbox', 'Events', 'Dashboard', 'Numbers']) {
    assert.match(source('views/' + name + 'View.vue'), /<Pagination\s+:loading="(?:devicesStore\.)?loading"/)
  }
})

test('audit failure keeps previous rows visible alongside the alert', () => {
  const settings = source('views/SettingsView.vue')
  assert.match(settings, /v-else-if="auditError"[^>]*role="alert"/)
  assert.match(settings, /v-if="auditItems.length" class="audit-table-wrap"/)
})

test('setup chunk failures can use retry styling without mounting LoginView', () => {
  assert.match(source('styles/app.css'), /\.login-retry \{/)
  assert.doesNotMatch(source('views/LoginView.vue'), /\.login-retry \{/)
})
