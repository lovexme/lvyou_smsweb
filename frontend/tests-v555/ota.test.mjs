import test from 'node:test'
import assert from 'node:assert/strict'
import { canUpgrade, checkedRows, mergeUpgradeResults, pendingText, isPending } from '../src/utils/ota555.js'

const candidate = {id: 12, currentVer: '1', newVer: '2', hasUpdate: true, ok: true}
test('OTA 消耗旧确认，缺项、重复和未知状态不能再次升级', () => {
  assert.equal(canUpgrade(candidate), true)
  for (const rows of [[], [candidate], [{id:12,status:'unknown'}],
    [{id:12,status:'latest'}, {id:12,status:'upgraded'}]]) {
    const [row] = mergeUpgradeResults([candidate], [12], rows)
    assert.ok(isPending(row))
    assert.equal(canUpgrade(row), false)
  }
})
test('OTA 将未触发与已受理未回读分开显示', () => {
  const precheck = {id:12,status:'unknown',pending:false,upgrade_status:'not_started',upgrade_triggered:false}
  assert.match(pendingText(precheck), /未触发升级/)
  assert.match(pendingText({status:'pending',upgrade_triggered:true}), /已受理/)
  assert.equal(canUpgrade({...candidate,newVer:' '}), false)
  assert.equal(canUpgrade({...candidate,newVer:'1'}), false)
  assert.equal(canUpgrade({...candidate,pending:true}), false)
})

test('单台与批量都只接受快照中唯一的设备行', () => {
  const candidate = { id: 1, ok: true, hasUpdate: true, currentVer: '1.0', newVer: '1.1' }
  const other = { ...candidate, id: 2 }
  assert.deepEqual(checkedRows([1], [other, candidate]), [candidate])
  const batch = checkedRows([1, 2, 3], [candidate, other, null, other])
  assert.deepEqual(batch.map(r => r.id), [1, 2, 3])
  assert.deepEqual(batch.filter(canUpgrade), [candidate])
  assert.equal(canUpgrade({ ...candidate, newVer: ' 1.0 ' }), false)
})
