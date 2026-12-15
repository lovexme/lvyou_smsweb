import test from 'node:test'
import assert from 'node:assert/strict'
import { appendTemplate, readTemplates, writeTemplates } from '../src/utils/smsTemplates.js'

test('templates: only explicitly stored fields, per-account isolation, conflicting updates', () => {
  const rows = new Map()
  const store = {getItem:k=>rows.get(k) ?? null, setItem:(k,v)=>rows.set(k,v), removeItem:k=>rows.delete(k)}
  const item = {name:'提醒', body:'请及时确认'}
  const first = writeTemplates(store,'A',[],[{...item, phone:'10086'}])
  assert.deepEqual(readTemplates(store,'A'), [item])
  assert.deepEqual(readTemplates(store,'B'), [])
  assert.throws(()=>writeTemplates(store,'A',[],[item]), /其他页面/)
  assert.throws(()=>writeTemplates(store,'A',first,[item,item]), /名称已使用/)
  writeTemplates(store,'A',first,[])
  assert.equal(rows.size,0)
})
test('templates: append preserves existing content and counts Unicode characters', () => {
  const base='✅'.repeat(499)
  assert.equal(appendTemplate(base,'🌱'),base+'🌱')
  assert.throws(()=>appendTemplate(base,'你好'), /500/)
})
