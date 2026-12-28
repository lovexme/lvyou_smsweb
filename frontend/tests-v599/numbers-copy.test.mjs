import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

const source = path => readFileSync(new URL('../src/' + path, import.meta.url), 'utf8')

test('numbers table offers a one-click copy action with accessible label', () => {
  const code = source('components/NumbersTable.vue')
  assert.match(code, /<th scope="col">操作<\/th>/)
  assert.match(code, /import \{ copyText \} from '\.\.\/utils\/clipboard'/)
  assert.match(code, /aria-label="'复制号码 ' \+ n\.number"/)
  assert.match(code, /@click="copyNumber\(n\)"/)
  // 复制结果要有提示，失败不能静默
  assert.match(code, /已复制号码/)
  assert.match(code, /复制失败/)
})

test('copyText uses clipboard API, falls back to execCommand and rejects empty input', async () => {
  const { copyText } = await import('../src/utils/clipboard.js')

  assert.equal(await copyText(''), false)
  assert.equal(await copyText(null), false)

  // 安全上下文：走 Clipboard API
  let written = null
  Object.defineProperty(globalThis, 'navigator', {
    configurable: true,
    value: { clipboard: { writeText: async text => { written = text } } }
  })
  assert.equal(await copyText('13800000000'), true)
  assert.equal(written, '13800000000')

  // 非安全上下文（内网 http）：navigator.clipboard 不存在，回退 textarea + execCommand
  let copied = null
  Object.defineProperty(globalThis, 'navigator', { configurable: true, value: {} })
  globalThis.document = {
    createElement: () => ({
      style: {}, setAttribute() {}, select() {}, value: ''
    }),
    body: {
      appendChild(el) { this._el = el },
      removeChild() {}
    },
    execCommand(cmd) {
      if (cmd !== 'copy') return false
      copied = globalThis.document.body._el.value
      return true
    }
  }
  assert.equal(await copyText('13800000001'), true)
  assert.equal(copied, '13800000001')
  delete globalThis.document
})
