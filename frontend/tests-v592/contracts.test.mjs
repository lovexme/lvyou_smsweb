import test from 'node:test'
import assert from 'node:assert/strict'
import {
  batchIssues, normalizeBatchResults, validPreview, validateTimelinePage,
  validateTimelineFilters, validateReadScope
} from '../src/utils/responseContracts.js'
import { mergeUpgradeResults } from '../src/utils/ota555.js'

const accepted = { id: 7, ok: true, status: 'accepted' }
test('batch status counts the requested ids and preserves explicit failures', () => {
  const bad = { id: 5, ok: false, error: 'offline' }
  const rows = normalizeBatchResults([5, 6, 7], { ok: false, results: [accepted, bad] }, 'restart')
  assert.equal(rows.length, 3)
  assert.equal(rows[0], bad)
  assert.equal(rows[1].id, 6)
  assert.equal(rows[1].unconfirmed, true)
  assert.equal(rows[2], accepted)
  assert.equal(batchIssues(rows), '1 台未确认，1 台失败')
})

test('HTML, malformed, duplicate, extra ids and contradictory results cannot confirm a batch', () => {
  for (const data of ['<html>', {}, null, { results: [null] }, { results: [accepted, accepted] },
    { results: [accepted, { ...accepted, id: 3 }] }, { results: [{ ...accepted, ok: 'true' }] },
    { ok: false, results: [accepted] }, { results: [accepted], success_count: 0 },
    { results: [{ ...accepted, status: 'pending' }] }, { results: [{ ...accepted, unconfirmed: true }] }]) {
    const [result] = normalizeBatchResults([7], data, 'restart')
    assert.equal(result.ok, false)
    assert.equal(result.unconfirmed, true)
  }
})

test('WiFi, SIM, config, OTA and forward require operation-specific evidence', () => {
  for (const [kind, row] of [
    ['wifi', { status: 'accepted', ssid_present: true, ssid: ' LAN ', verified: false }],
    ['sim', { verified: true, status: 'verified' }],
    ['config', { changed: false }],
    ['config', { changed: true, snapshot_id: 6, rollback: 'not_needed' }],
    ['forward', { status: 'ok', verified: 'readback' }],
    ['otaCheck', { hasUpdate: true, newVer: 'v2', currentVer: 'v1', status: 'update_available' }]
  ]) {
    const data = { results: [{ id: 7, ok: true, ...row }] }
    const [first, second] = normalizeBatchResults([7, 8], data, kind, ' LAN ')
    assert.equal(first.ok, true, kind)
    assert.equal(second.unconfirmed, true)
    assert.equal(normalizeBatchResults([7], { results: [accepted] }, kind)[0].unconfirmed, true, kind)
    if (kind === 'wifi') assert.equal(normalizeBatchResults([7], data, kind, 'LAN')[0].ok, false)
  }
  const failed = { id: 6, ok: false, snapshot_id: 2, rollback: 'failed', error: 'verify' }
  assert.equal(normalizeBatchResults([6], { results: [failed] }, 'config')[0], failed)
})

test('execution needs a complete preview of the selected devices', () => {
  const p = { preview_id: 'demo' }
  const a = { id: 1 }, b = { id: 2 }
  assert.equal(validPreview([1, 2], p, [b, a]), true)
  for (const rows of [null, [], [a], [a, a], [a, { id: 3 }], [a, { ...b, unconfirmed: true }]]) {
    assert.equal(validPreview([1, 2], p, rows), false)
  }
  assert.equal(validPreview([1, 2], {}, [a, b]), false)
})

test('OTA cannot claim an upgrade without verifying the selected target version', () => {
  const prev = { id: 7, newVer: 'v2', hasUpdate: true }
  const upgraded = { id: 7, ok: true, status: 'upgraded', verified: true, currentVer: 'v2', newVer: 'v2', readback_status: 'verified' }
  for (const rows of [[{ ...upgraded, verified: false }], [{ ...upgraded, currentVer: 'v1' }], [upgraded, { id: 99 }]]) {
    assert.equal(mergeUpgradeResults([prev], [7], rows)[0].status, 'unknown')
  }
  assert.equal(mergeUpgradeResults([prev], [7], [upgraded])[0].status, 'upgraded')
})

test('events and calls keep old pages when the response does not match the requested page', () => {
  const params = { page: 1, page_size: 20 }
  const body = { ...params, total: 1, pages: 1, items: [{ id: 1, msg_type: 501, summary: 'text' }] }
  assert.equal(validateTimelinePage(body, params).total, 1)
  assert.equal(validateTimelinePage({ ...body, items: [{ id: 1, direction: 'incoming', state: 'ended' }] }, params, true).total, 1)
  for (const invalid of ['html', {}, { ...body, page: 2 }, { ...body, pages: 0 }, { ...body, items: [] },
    { ...body, items: [{}] }, { ...body, total: 2 }]) {
    assert.throws(() => validateTimelinePage(invalid, params))
  }
  assert.throws(() => validateTimelinePage(body, params, true))
  for (const deviceId of ['a', '0', '3.4', '1e3', '-1']) {
    assert.throws(() => validateTimelineFilters({ deviceId, from: '', to: '' }))
  }
  assert.throws(() => validateTimelineFilters({ deviceId: '1', from: 2, to: 1 }))
  assert.doesNotThrow(() => validateTimelineFilters({ deviceId: '1', from: 0, to: 0 }))
})

test('read confirmation requires matching, self-consistent unread and retention counts', () => {
  const scope = { q: 'a%_', unread: 2, through_id: 9, expired: 1 }
  const page = { total: 3, unread_count: 4, read_scope: scope }
  assert.equal(validateReadScope(page, 'a%_'), scope)
  for (const change of [{ q: '' }, { unread: 4 }, { through_id: 0 }, { expired: 3 }, { expired: -1 }]) {
    assert.throws(() => validateReadScope({ ...page, read_scope: { ...scope, ...change } }, 'a%_'))
  }
})
