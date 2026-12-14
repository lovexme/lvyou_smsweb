import test from 'node:test'
import assert from 'node:assert/strict'
import { createHistory, taskHistory, trackBatches } from '../src/stores/tasks.js'
import { runSessionResets } from '../src/utils/sessionReset.js'
const request = (path='wifi') => ({ method:'post',url:'/api/devices/batch/'+path,data:{device_ids:[1,2,3,4],text:'private'} })
test('仅收录批量写入，按目标归类，未知结果不记成功',()=>{
  const h=createHistory()
  let tasks
  h.subscribe(t=>tasks=t)
  for(const path of ['wifi/preview','config/read','ota/check','enhanced-forward/preview']) h.start(request(path))
  assert.equal(tasks.length,0)
  const key=h.start(request('restart'))
  assert.equal(tasks[0].done,false)
  h.finish(key,{status:200,data:{results:[{id:2,ok:false,error:'private'},{id:1,ok:true},{id:3,ok:true,status:'accepted'}]}})
  assert.deepEqual(tasks[0].counts,{success:1,failed:1,unknown:2,latest:0})
  assert.ok(!JSON.stringify(tasks).includes('private'))
})
test('失败与断网区分、清空已完成不影响在途、记录上限',()=>{
  const h=createHistory()
  let tasks
  h.subscribe(t=>tasks=t)
  const running=h.start(request())
  for(let i=0;i<34;i++) h.finish(h.start(request()),{status:409})
  assert.equal(tasks.length,31)
  assert.equal(tasks[0].counts.failed,4)
  h.clearFinished()
  assert.equal(tasks.length,1)
  h.finish(running)
  assert.equal(tasks[0].counts.unknown,4)
})
test('响应返回顺序和会话切换不会串任务',async()=>{
  let start,ok,fail,tasks
  trackBatches({interceptors:{request:{use(f){start=f}},response:{use(f,g){ok=f;fail=g}}}})
  const off=taskHistory.subscribe(t=>tasks=t)
  const a=start(request()),b=start(request('delete'))
  ok({config:a,status:200,data:{results:[{id:1,ok:true}]}})
  assert.equal(tasks[0].done,false)
  assert.equal(tasks[1].counts.success,1)
  runSessionResets()
  await assert.rejects(fail(Object.assign(Error('timeout'),{config:b})))
  assert.equal(tasks.length,0)
  off()
})
