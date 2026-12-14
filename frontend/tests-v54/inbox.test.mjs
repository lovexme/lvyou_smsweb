import assert from 'node:assert/strict'
import test from 'node:test'
import { fetchVisiblePage, segmentLabel, segmentMeta } from '../src/utils/inbox54.js'

test('21 条未读减至 20 条，自动重取第 1 页，保留筛选条件',async () => {
  const requests = []
  const r = await fetchVisiblePage(async params => {
    requests.push(params)
    return { total:20, pages:1, items:params.page === 1 ? Array(20).fill({}) : [] }
  }, {page:2, unread:1, q:'关键词'}, () => true)
  assert.equal(r.page, 1)
  assert.equal(r.data.items.length, 20)
  assert.deepEqual(requests.map(x=>x.page), [2,1])
  assert.equal(requests[1].unread,1)
  assert.equal(requests[1].q,'关键词')
})
test('计数清零回首页，失效响应不再补发', async () => {
  let calls=0
  const request = async () => { calls++;return {total:0,pages:0,items:[]} }
  assert.equal((await fetchVisiblePage(request,{page:4},()=>true)).page,1)
  assert.equal(await fetchVisiblePage(request,{page:4},()=>false),null)
  assert.equal(calls,2)
})
test('多段短信准确区分失败、等待、投递中与已送达', () => {
  const parts=[{mr:0,status:'delivered',smsSt:0},{mr:1,status:'failed',smsSt:65}]
  assert.equal(segmentLabel(parts),'已送达 1/2 段 · 1 段失败')
  assert.equal(segmentMeta({status:'pending',smsSt:null}).label,'等回执')
  assert.equal(segmentMeta({status:'pending',smsSt:96}).label,'投递中')
})
