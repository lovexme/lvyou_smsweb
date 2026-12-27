import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

const source = path => readFileSync(new URL('../src/' + path, import.meta.url), 'utf8')

test('compact pages keep the header actions, retry and manual setup without duplicate controls', () => {
  for (const view of ['InboxView', 'PushSetupView']) {
    const code = source('views/' + view + '.vue')
    assert.match(code, /<AppHeader[^>]*@refresh=/)
    assert.doesNotMatch(code, /@click="(?:reload\(page\)|loadStatus)"/)
  }
  assert.match(source('views/InboxView.vue'), /reload\(retryPage \?\? page\)/)
  assert.doesNotMatch(source('views/PushSetupView.vue'), /一键下发到设备/)
  assert.match(source('views/PushSetupView.vue'), /复制地址/)
  assert.match(source('views/DashboardView.vue'), /v-if="selectedCount" class="toolbar-right"/)
  assert.match(source('components/DeviceGrid.vue'), /v-if="expanded === d.id" class="card-ops"/)
})
