import {test} from 'node:test'
import assert from 'node:assert/strict'
import {parseLayout} from '../src/utils/layout.js'
test('classic standard is default even with corrupt preferences',()=>{
  for (const raw of [null,'bad','{"mode":{"toString":null},"density":["detailed"]}','null','{}','{"mode":"constructor","density":"x","collapsed":"false"}']) {
    assert.deepEqual(parseLayout(raw),{mode:'classic',density:'standard',collapsed:false})
  }
})
test('restore only display preferences',()=>{
  const expected={mode:'modern',density:'compact',collapsed:true}
  assert.deepEqual(parseLayout(JSON.stringify({...expected,selectedIds:[42],content:'demo'})),expected)
})
