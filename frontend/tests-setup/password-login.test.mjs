import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

const source = (path) => readFileSync(new URL('../src/' + path, import.meta.url), 'utf8')

test('password-only login sends no user name or trimmed password', async () => {
  const api = source('api/endpoints.js')
  const login = api.slice(api.indexOf('export async function loginApi('), api.indexOf('export function logoutApi('))
  const requests = []
  const context = {
    T_NORMAL: { timeout: 30000 },
    api: {
      async post(path, body) {
        requests.push({ path, body: JSON.parse(JSON.stringify(body)) })
        return { data: { ok: true, username: 'legacy-identity' } }
      }
    }
  }
  runInNewContext(login.replace('export ', ''), context)
  const result = await context.loginApi('  UI secret  ')
  assert.equal(result.username, 'legacy-identity')
  assert.deepEqual(requests, [{ path: '/api/login', body: { password: '  UI secret  ' } }])
})

test('entry forms do not render username fields or infer account names', () => {
  const login = source('views/LoginView.vue')
  const setup = source('views/SetupView.vue')
  for (const page of [login, setup]) {
    assert.doesNotMatch(page, /autocomplete="username"|setup-account|login-username|\.uiUser/)
  }
  assert.match(login, /authStore\.login\(password\.value\)/)
  assert.match(login, /autocomplete="current-password"/)
  assert.match(setup, /autocomplete="new-password"/)
  assert.match(setup, /id="setup-confirm"/)
  assert.doesNotMatch(source('api/setup.js'), /!data\.username/)
})
