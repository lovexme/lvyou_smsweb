import test from 'node:test'
import assert from 'node:assert/strict'
import { savedTask } from '../src/stores/tasks.js'
test('服务器任务显示操作类型与回滚状态，待确认不算成功', () => {
  const sample = { kind:'config/write', done:true, devices:[
    { id:1, status:'failed', rollback:'conflict', snapshot_id:3 },
    { id:2, status:'accepted' },
    { id:3, status:'success' }
  ] }
  const t = savedTask(sample)
  assert.equal(t.label, '配置写入')
  assert.equal(t.devices[0].rollback, 'conflict')
  assert.equal(t.devices[0].snapshot_id, 3)
  assert.deepEqual(t.counts,{ success:1, failed:1, latest:0, unknown:1 })
  assert.equal(savedTask({...sample,done:false}).devices[0].status,'running')
})
