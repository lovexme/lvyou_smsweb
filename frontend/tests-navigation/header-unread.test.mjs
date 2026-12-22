import { test } from 'node:test'
import assert from 'node:assert/strict'
import { headerUnread, refreshHeaderUnread, setHeaderUnread } from '../src/utils/headerUnread.js'
import { runSessionResets } from '../src/utils/sessionReset.js'

test('header requests coalesce during route swaps and preserve the last count', async () => {
  runSessionResets()
  let resolve
  let requests = 0
  const load = () => { requests++; return new Promise(r => { resolve = r }) }
  const first = refreshHeaderUnread(load)
  assert.equal(refreshHeaderUnread(load), first)
  await Promise.resolve()
  resolve(6)
  await first
  assert.equal(headerUnread.value, 6)
  await refreshHeaderUnread(load)
  assert.equal(requests, 1)
})

test('session change invalidates old responses and clears the displayed count', async () => {
  runSessionResets()
  let resolve
  const old = refreshHeaderUnread(() => new Promise(r => { resolve = r }))
  await Promise.resolve()
  runSessionResets()
  assert.equal(headerUnread.value, null)
  await refreshHeaderUnread(async () => 1)
  resolve(99)
  await old
  assert.equal(headerUnread.value, 1)
})

test('authoritative inbox zero supersedes a header response still in flight', async () => {
  runSessionResets()
  let resolve
  const old = refreshHeaderUnread(() => new Promise(r => { resolve = r }))
  await Promise.resolve()
  setHeaderUnread(0)
  resolve(8)
  await old
  assert.equal(headerUnread.value, 0)
})
