import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { loadNumberRemarks, numberRemark, setNumberRemark } from '../src/utils/numberRemarks.js'

function withStorage(run) {
  const previous = globalThis.localStorage
  const data = new Map()
  globalThis.localStorage = {
    getItem: key => data.has(key) ? data.get(key) : null,
    setItem: (key, value) => data.set(key, String(value)),
  }
  try { return run(data) } finally {
    if (previous === undefined) delete globalThis.localStorage
    else globalThis.localStorage = previous
  }
}

test('号码备注按设备实例和槽位隔离、持久化，清空后移除', () => withStorage(data => {
  const sim1 = { deviceId: 4, instance_id: 'instance-a', slot: 1, number: '13800000000' }
  const sim2 = { ...sim1, slot: 2, number: '13900000000' }
  const otherInstance = { ...sim1, instance_id: 'instance-b' }
  let remarks = setNumberRemark({}, sim1, '主用卡')
  remarks = setNumberRemark(remarks, sim2, '备用卡')
  assert.equal(numberRemark(sim1, remarks), '主用卡')
  assert.equal(numberRemark(sim2, remarks), '备用卡')
  assert.equal(numberRemark(otherInstance, remarks), '')
  assert.deepEqual(loadNumberRemarks(), remarks)
  remarks = setNumberRemark(remarks, sim1, '   ')
  assert.equal(numberRemark(sim1, remarks), '')
  assert.equal(data.get('lvyou.numberRemarks'), JSON.stringify({ 'instance-a|4|2': '备用卡' }))
}))

test('号码备注限制为 80 字，并忽略损坏的本地存储', () => withStorage(data => {
  const sim = { deviceId: 1, instance_id: 'a', slot: 1 }
  const long = '字'.repeat(100)
  const remarks = setNumberRemark({}, sim, long)
  assert.equal(numberRemark(sim, remarks).length, 80)
  data.set('lvyou.numberRemarks', '{bad json')
  assert.deepEqual(loadNumberRemarks(), {})
}))

test('号码列表提供备注编辑入口并显示已有备注', async () => {
  const source = await readFile(new URL('../src/components/NumbersTable.vue', import.meta.url), 'utf8')
  assert.match(source, /@click="editRemark\(n\)"/)
  assert.match(source, /numberRemark\(n, remarks\)/)
  assert.match(source, /title="numberRemark\(n, remarks\) \|\| '添加号码备注'"/)
  assert.match(source, /useDialogStore\(\)/)
})
