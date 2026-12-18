import test from 'node:test'
import assert from 'node:assert/strict'
import { canUpgrade, mergeUpgradeResults, pendingText, isPending } from '../src/utils/ota555.js'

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
