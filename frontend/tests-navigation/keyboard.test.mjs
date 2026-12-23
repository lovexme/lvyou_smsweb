import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

const source = rel => readFileSync(new URL('../src/' + rel, import.meta.url), 'utf8')
const ref = value => ({ value })
function event(key, target, extra = {}) {
  return { key, target, prevented: false, stopped: false,
    preventDefault() { this.prevented = true },
    stopPropagation() { this.stopped = true },
    ...extra }
}

test('confirm focuses only after v-if renders, cancels by default when dangerous, traps Tab and returns focus', () => {
  const queue = []
  const document = { body: {}, activeElement: null }
  const element = () => ({ isConnected: true, focus() { document.activeElement = this } })
  const opener = element(), close = element(), cancel = element(), accept = element(), dialog = element()
  const buttons = [close, cancel, accept]
  dialog.querySelectorAll = () => buttons
  document.activeElement = opener
  const ctx = {
    document, ref, confirmState: ref(null),
    dialogStore: {
      isDialogOpen: false,
      _resolveConfirm(result) { ctx.result = result }
    },
    watch(_state, fn) { ctx.observe = fn },
    nextTick(fn) { queue.push(fn) }
  }
  const code = source('components/ConfirmModal.vue')
  runInNewContext(code.slice(code.indexOf('const dialogRef'), code.indexOf('onMounted(()')), ctx)
  const flush = () => { while (queue.length) queue.shift()() }
  // The watch happens before the template renders: all button refs are null.
  const danger = { danger: true }
  ctx.confirmState.value = danger
  ctx.dialogStore.isDialogOpen = true
  ctx.observe(danger, null)
  runInNewContext('dialogRef.value=dialog; cancelBtnRef.value=cancelElement; confirmBtnRef.value=accept', Object.assign(ctx, { dialog, cancelElement: cancel, accept }))
  flush()
  assert.equal(document.activeElement, cancel)
  accept.focus()
  const forward = event('Tab', accept)
  ctx.onKeydown(forward)
  assert.equal(forward.prevented, true)
  assert.equal(document.activeElement, close)
  const backwards = event('Tab', close, { shiftKey: true })
  ctx.onKeydown(backwards)
  assert.equal(document.activeElement, accept)
  assert.equal(backwards.prevented, true)
  const esc = event('Escape', accept)
  ctx.onKeydown(esc)
  assert.equal(ctx.result, false)
  assert.equal(esc.prevented, true)
  assert.equal(esc.stopped, true)
  ctx.confirmState.value = null
  ctx.dialogStore.isDialogOpen = false
  ctx.observe(null, danger)
  document.activeElement = document.body // browser detached v-if content
  flush()
  assert.equal(document.activeElement, opener)

  // A replaced dialog cannot have its focus stolen by the old deferred callback.
  const safe = { danger: false }
  ctx.confirmState.value = danger
  ctx.observe(danger, null)
  ctx.confirmState.value = safe
  ctx.observe(safe, danger)
  flush()
  assert.equal(document.activeElement, accept)
})

test('sender options keyboard selection, navigation and Esc use current options only', () => {
  let focused, selected, closed, toggled
  const element = () => ({ focus() { focused = this } })
  const search = element(), trigger = element(), clear = element(), one = element(), two = element()
  const choices = [clear, one, two]
  const options = [{ value: 'synthetic-first' }, { value: 'synthetic-second' }]
  const ctx = {
    props: { disabled: false }, isOpen: ref(true), searchRef: ref(search), triggerRef: ref(trigger),
    rootRef: ref({ querySelectorAll: () => choices }), options: ref(options),
    select(opt) { selected = opt },
    close(restore) { closed = restore },
    toggle() { toggled = true }
  }
  const code = source('components/SenderSelect.vue')
  runInNewContext(code.slice(code.indexOf('function onKeydown('), code.indexOf('function onFocusout(')), ctx)
  ctx.onKeydown(event('ArrowDown', search))
  assert.equal(focused, clear)
  ctx.onKeydown(event('ArrowDown', clear))
  assert.equal(focused, one)
  ctx.onKeydown(event('End', one))
  assert.equal(focused, two)
  ctx.onKeydown(event('Home', two))
  assert.equal(focused, clear)
  ctx.onKeydown(event('ArrowUp', clear))
  assert.equal(focused, search)
  const end = event('End', search)
  ctx.onKeydown(end)
  assert.equal(end.prevented, false)
  ctx.onKeydown(event('ArrowUp', search))
  assert.equal(focused, two)
  ctx.onKeydown(event('Enter', one, { isComposing: true }))
  assert.equal(selected, undefined)
  ctx.onKeydown(event('Enter', one))
  assert.equal(selected, options[0])
  ctx.onKeydown(event(' ', clear))
  assert.equal(selected, null)
  const esc = event('Escape', search)
  ctx.onKeydown(esc)
  assert.equal(closed, true)
  assert.equal(esc.stopped, true)
  ctx.isOpen.value = false
  ctx.onKeydown(event('ArrowDown', trigger))
  assert.equal(toggled, true)
  assert.match(code, /role="option" tabindex="-1"/)
})

test('theme toggle survives route remount when localStorage is unavailable', () => {
  const styles = new Set()
  const ctx = {
    ref, onMounted(fn) { fn() },
    window: { matchMedia() { return { matches: true } } },
    document: { documentElement: { classList: { add: x => styles.add(x), remove: x => styles.delete(x) } } },
    localStorage: { getItem() { throw Error() }, setItem() { throw Error() } }
  }
  const code = source('composables/useTheme.js')
  runInNewContext(code.replace(/^import[^\n]+\n/, '').replace(/export function /g, 'function '), ctx)
  ctx.loadTheme()
  assert.equal(styles.has('dark-theme'), true)
  ctx.toggleTheme()
  assert.equal(styles.has('light-theme'), true)
  ctx.useTheme()
  ctx.useTheme()
  assert.equal(styles.has('dark-theme'), false)
  assert.equal(styles.has('light-theme'), true)
})

test('overview refresh hidden specifically when independent panels provide their own refresh', () => {
  const code = source('views/OperationsView.vue')
  const ctx = { tab: ref('overview'), computed(fn) { return { get value() { return fn() } } } }
  runInNewContext(code.slice(code.indexOf('const hasOverviewRefresh'), code.indexOf('const ops =')), ctx)
  for (const tab of ['overview', 'alerts', 'timeline', 'tasks', 'backups', 'database']) {
    ctx.tab.value = tab
    assert.equal(runInNewContext('hasOverviewRefresh.value', ctx), !['tasks', 'backups', 'database'].includes(tab))
  }
  assert.match(code, /:show-refresh="hasOverviewRefresh"/)
})
