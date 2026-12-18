import assert from 'node:assert/strict'
import test from 'node:test'
import { fileURLToPath } from 'node:url'
import { createPinia, setActivePinia } from 'pinia'
import { createServer } from 'vite'

const deferred = () => {
  let resolve
  const promise = new Promise(done => { resolve = done })
  return { resolve, promise }
}
const card = { deviceId: 17, slot: 2, number: '5550102', available: true }
const chosen = [card.deviceId, card.slot, card.number].join('|')
const numbers = { items: [card], pages: 1 }

test('拨号预检取消不下发；短信响应不抹掉改写后的草稿', { timeout: 10000 }, async t => {
  const server = await createServer({
    root: fileURLToPath(new URL('..', import.meta.url)),
    configFile: false,
    server: { middlewareMode: true, hmr: false, watch: null },
    appType: 'custom'
  })
  t.after(() => server.close())
  setActivePinia(createPinia())
  const { api } = await server.ssrLoadModule('/src/api/client.js')
  const { useMessaging, resetMessagingSession } = await server.ssrLoadModule('/src/composables/useMessaging.js')
  const { useNoticeStore } = await server.ssrLoadModule('/src/stores/notice.js')
  t.after(() => { resetMessagingSession(); useNoticeStore().clear() })

  const doc = Object.getOwnPropertyDescriptor(globalThis, 'document')
  Object.defineProperty(globalThis, 'document', { value: { cookie: '' }, configurable: true })
  t.after(() => {
    if (doc) Object.defineProperty(globalThis, 'document', doc)
    else delete globalThis.document
  })

  const posts = []
  const started = deferred()
  const numbersResult = deferred()
  const smsStarted = deferred()
  const smsResult = deferred()
  let holdNumbers = true
  api.defaults.adapter = async config => {
    if (config.url === '/api/numbers') {
      started.resolve()
      return { data: holdNumbers ? await numbersResult.promise : numbers }
    }
    posts.push({ url: config.url, body: JSON.parse(config.data) })
    assert.equal(config.url, '/api/sms/send-direct')
    smsStarted.resolve()
    return { data: await smsResult.promise }
  }

  const form = useMessaging()
  form.dialSender.value = chosen
  form.dialPhone.value = '5550103'
  const dial = form.dial()
  await started.promise
  assert.equal(form.checkingDialCard.value, true)
  await form.hangup()
  numbersResult.resolve(numbers)
  await dial
  assert.equal(form.checkingDialCard.value, false)
  assert.match(form.dialStatusText.value, /已取消拨号/)
  assert.deepEqual(posts, [])

  holdNumbers = false
  form.fromSelected.value = chosen
  form.toPhone.value = '5550104'
  form.content.value = '原来的草稿'
  const send = form.send()
  await smsStarted.promise
  form.toPhone.value = '5550105'
  smsResult.resolve({ status: 'accepted' })
  await send
  assert.equal(form.fromSelected.value, chosen)
  assert.equal(form.toPhone.value, '5550105')
  assert.equal(form.content.value, '原来的草稿')
  assert.equal(posts.length, 1)
  assert.equal(posts[0].body.expected_number, card.number)
})
