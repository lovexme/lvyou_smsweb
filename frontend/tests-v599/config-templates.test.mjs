import test from 'node:test'
import assert from 'node:assert/strict'
import { addConfigTemplate, removeConfigTemplate, loadConfigTemplates, saveConfigTemplates } from '../src/utils/configTemplates.js'

test('配置模板按名称去重并置顶，最多 20 条', () => {
  let list = []
  for (let i = 1; i <= 22; i++) list = addConfigTemplate(list, { name: '模板' + i, pattern: 'p' + i })
  assert.equal(list.length, 20)
  assert.equal(list[0].name, '模板22')
  list = addConfigTemplate(list, { name: '模板5', pattern: 'new', replacement: 'r', flags: 'i' })
  assert.equal(list.length, 20)
  assert.equal(list[0].name, '模板5')
  assert.equal(list.filter(t => t.name === '模板5').length, 1)
  assert.equal(list[0].flags, 'i')
})

test('空名称不入库，删除按名称移除', () => {
  const list = addConfigTemplate([], { name: '  ', pattern: 'x' })
  assert.equal(list.length, 0)
  const two = addConfigTemplate(addConfigTemplate([], { name: 'A', pattern: '1' }), { name: 'B', pattern: '2' })
  assert.deepEqual(removeConfigTemplate(two, 'A').map(t => t.name), ['B'])
})

test('模板读写 localStorage，坏数据回落空数组', () => {
  const data = new Map()
  const prev = globalThis.localStorage
  globalThis.localStorage = {
    getItem: k => data.has(k) ? data.get(k) : null,
    setItem: (k, v) => data.set(k, String(v))
  }
  try {
    saveConfigTemplates(addConfigTemplate([], { name: 'T', pattern: 'a', replacement: 'b', flags: 's' }))
    assert.equal(loadConfigTemplates()[0].name, 'T')
    data.set('lvyou.configTemplates', '{"bad":1}')
    assert.deepEqual(loadConfigTemplates(), [])
  } finally {
    if (prev === undefined) delete globalThis.localStorage
    else globalThis.localStorage = prev
  }
})
