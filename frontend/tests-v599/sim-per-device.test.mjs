import test from 'node:test'
import assert from 'node:assert/strict'
import {
  buildSimRows,
  simChangePlan,
  groupSimChanges,
  simChangeSummary
} from '../src/utils/simPerDevice.js'

const device = (id, sim1, sim2) => ({
  id,
  ip: `192.168.1.${id}`,
  alias: `设备${id}`,
  sims: { sim1: { number: sim1 }, sim2: { number: sim2 } }
})

test('逐台行按设备当前号码预填，缺设备时回落到 #id', () => {
  const rows = buildSimRows([3, 9], [device(3, '13800000000', '')], { 9: '设备九' })
  assert.equal(rows[0].label, '设备3')
  assert.equal(rows[0].sim1, '13800000000')
  assert.equal(rows[0].orig1, '13800000000')
  assert.equal(rows[0].sim2, '')
  assert.equal(rows[1].label, '设备九')
  assert.equal(rows[1].sim1, '')
})

test('只下发改动：未改=不变，留空=清空，其它=修改', () => {
  const rows = buildSimRows([1, 2], [device(1, '13800000001', '13900000001'), device(2, '13800000002', '')])
  rows[0].sim1 = '13800000001'   // 原样
  rows[0].sim2 = ''              // 清空
  rows[1].sim1 = '13800000099'   // 修改
  rows[1].sim2 = ''              // 原本就是空，不算改动
  const { pending, error } = simChangePlan(rows)
  assert.equal(error, '')
  assert.deepEqual(pending.map(p => [p.id, p.sim1, p.sim2]), [[1, null, ''], [2, '13800000099', null]])
})

test('号码格式非法时报错并给出设备名', () => {
  const rows = buildSimRows([1], [device(1, '', '')])
  rows[0].sim1 = '12'
  const { pending, error } = simChangePlan(rows)
  assert.equal(pending.length, 0)
  assert.match(error, /设备1/)
})

test('同值合并为一次批量请求，不同值分开，keep/clear/set 映射正确', () => {
  const groups = groupSimChanges([
    { id: 1, label: 'A', sim1: '13800000001', sim2: null },
    { id: 2, label: 'B', sim1: '13800000001', sim2: null },
    { id: 3, label: 'C', sim1: null, sim2: '' }
  ])
  assert.equal(groups.length, 2)
  assert.deepEqual(groups[0], {
    device_ids: [1, 2],
    sim1: { action: 'set', number: '13800000001' },
    sim2: { action: 'keep' }
  })
  assert.deepEqual(groups[1], {
    device_ids: [3],
    sim1: { action: 'keep' },
    sim2: { action: 'clear' }
  })
})

test('确认文案逐台列出动作，超出 5 台给出总数', () => {
  const many = Array.from({ length: 7 }, (_, i) => ({
    id: i + 1, label: `设备${i + 1}`, sim1: '13800000000', sim2: ''
  }))
  const text = simChangeSummary(many)
  assert.match(text, /设备1：SIM1 改为 13800000000，SIM2 清空/)
  assert.match(text, /等 7 台/)
})
