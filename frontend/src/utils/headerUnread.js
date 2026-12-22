import { readonly, ref } from 'vue'
import { registerSessionReset } from './sessionReset.js'

const count = ref(null)
let epoch = 0
let updatedAt = -Infinity
let pending = null

export const headerUnread = readonly(count)

function normalize(value) {
  return Number.isSafeInteger(value) && value >= 0 ? value : null
}

export function setHeaderUnread(value) {
  const number = normalize(value)
  if (number === null) return
  // A fresh authoritative inbox update supersedes a pending header fetch.
  epoch++
  pending = null
  count.value = number
  updatedAt = Date.now()
}

export function refreshHeaderUnread(fetchCount) {
  if (pending) return pending
  if (Date.now() - updatedAt < 5000) return Promise.resolve()
  const current = epoch
  const request = Promise.resolve().then(() => current === epoch ? fetchCount() : null).then(value => {
    if (current === epoch) setHeaderUnread(value)
  }).catch(() => {
    // Keep the last known count on transient failures within the same session.
  }).finally(() => {
    if (pending === request) pending = null
  })
  pending = request
  return request
}

registerSessionReset(() => {
  epoch++
  count.value = null
  updatedAt = -Infinity
  pending = null
})
