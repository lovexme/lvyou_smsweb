import { test } from 'node:test'
import assert from 'node:assert/strict'
import { preferences, trendRows } from '../src/utils/workbench.js'

test('workbench restores only allowed identifiers in order, caps shortcuts, and discards message data',()=>{
  const value=preferences(JSON.stringify({
    order:['recent','recent','bad'], hidden:['unknown','alerts'], content:'secret',
    quick:['ota','sms','sms','constructor','dial','events','push',false], hourly:true
  }))
  assert.deepEqual(value,{ order:['recent','trend','alerts'],hidden:['alerts'],quick:['ota','sms','dial','events'],hourly:true })
})

test('invalid or unusable workbench configuration recovers to the defaults',()=>{
  const defaults=preferences()
  for(const raw of ['null','{','[]','{"order":12,"quick":[{}],"hourly":"true"}',
    '{"hidden":["recent","alerts","trend"],"quick":[]}']) {
    assert.deepEqual(preferences(raw),defaults)
  }
})

test('daily and hourly counts follow UTC+8 across midnight',()=>{
  const ts=Date.parse('2026-01-01T16:00:00Z')/1000
  const report={hours:[{hour:ts-3600,incoming:1,outgoing:0},{hour:ts,incoming:0,outgoing:2}],
    days:[{day:ts,incoming:3,outgoing:5}]}
  assert.deepEqual(trendRows(report,true).map(p=>[p.label,p.incoming,p.outgoing]),[['23时',1,0],['00时',0,2]])
  assert.equal(trendRows(report,false)[0].label,'01/02')
  assert.deepEqual(trendRows({},true),[])
})
