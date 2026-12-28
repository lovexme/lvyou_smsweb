import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

const source = path => readFileSync(new URL('../src/' + path, import.meta.url), 'utf8')

test('message panel exposes local SMS templates without touching the send flow', () => {
  const code = source('components/MessagePanel.vue')
  assert.match(code, /aria-label="常用短信模板"/)
  assert.match(code, /@click="saveTemplate"/)
  assert.match(code, /@click="deleteTemplate"/)
  assert.match(code, /emit\('update:content', hit\.text\)/)
  // 模板只改 content，不改号码/发送卡
  assert.doesNotMatch(code, /saveTemplate[\s\S]{0,400}update:toPhone/)
})

test('templates dedupe by text, cap at 20 and can be removed', async () => {
  const { addTemplate, removeTemplate, loadTemplates, saveTemplates } = await import('../src/utils/smsTemplates.js')
  let list = []
  list = addTemplate(list, '  你好，请回复确认  ')
  assert.equal(list.length, 1)
  assert.equal(list[0].text, '你好，请回复确认')
  list = addTemplate(list, '第二条内容')
  assert.equal(list[0].text, '第二条内容', '新模板排在前面')
  list = addTemplate(list, '你好，请回复确认')
  assert.equal(list.length, 2, '同内容不重复')
  assert.equal(list[0].text, '你好，请回复确认')
  // 超过 20 条只保留最新 20 条
  for (let i = 0; i < 25; i++) list = addTemplate(list, '批量模板 ' + i)
  assert.equal(list.length, 20)
  const removed = removeTemplate(list, list[0].id)
  assert.equal(removed.length, 19)
  // 空内容不新增
  assert.equal(addTemplate(list, '   '), list)

  // localStorage 读写
  const store = {}
  globalThis.localStorage = {
    getItem: k => (k in store ? store[k] : null),
    setItem: (k, v) => { store[k] = v }
  }
  saveTemplates(list)
  assert.equal(loadTemplates().length, 20)
  globalThis.localStorage = { getItem: () => 'not json', setItem() {} }
  assert.deepEqual(loadTemplates(), [])
})
