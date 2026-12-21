import test from 'node:test'
import assert from 'node:assert/strict'
import {
  canAutoSelect, parseTarget, previousRange, privateHint, rememberRange,
  scanHints, scanPayload, scanReasons, scanSummary
} from '../src/utils/scanTarget.js'

test('IPv6, names, public IPs and invalid octets cannot suggest a board subnet', () => {
  for (const host of ['[fd00::1]', 'nas.lan', '203.0.113.1', '127.0.0.1', '10.0.1.256', '172.32.1.1', '172.15.0.1', '10.001.0.4', '192.168.0.2:80']) {
    assert.equal(privateHint(host), '')
  }
})

test('private candidates are unique and identify their source', () => {
  assert.deepEqual(scanHints([{ip: '10.8.9.1'}, {ip: '10.8.9.2'}, {ip: '192.168.2.5'}], '172.31.1.5'), [
    {cidr: '10.8.9.0/24', source: '已有设备'},
    {cidr: '192.168.2.0/24', source: '已有设备'},
    {cidr: '172.31.1.0/24', source: '面板地址'}
  ])
  assert.deepEqual(scanHints([], 'nas.example'), [])
})

test('manual targets mirror backend ranges and enforce the IPv4 host limit', () => {
  assert.deepEqual(parseTarget(' 192.168.2.1/255.255.255.255 '), { cidr: '192.168.2.1', single: true, total: 1 })
  assert.deepEqual(parseTarget('172.31.253.19/22'), { cidr: '172.31.252.0/22', single: false, total: 1022 })
  assert.deepEqual(parseTarget('10.4.7.255/31'), { cidr: '10.4.7.254/31', single: false, total: 2 })
  assert.deepEqual(parseTarget('10.4.7.255/255.255.255.0'), { cidr: '10.4.7.0/24', single: false, total: 254 })
  for (const input of ['10.0.0.0/21', '10.0.0.1/33', '10.0.0.1/255.255.0.255', '10.0.0.1/', '10.0.0.1/24/32',
    '10.0.0.2:8080','admin@10.0.0.2', '192.168.3.256', 'fd11::2', '[::ffff:10.0.0.1]', '127.0.0.1', '172.32.8.4']) {
    assert.equal(parseTarget(input), null, input)
  }
})

test('automatic detection requires an eligible network on new deployments, older servers stay compatible', () => {
  assert.equal(canAutoSelect({ mode: 'likely_bridge', automatic: null }), false)
  assert.equal(canAutoSelect({ mode: 'likely_host', automatic: '::1' }), false)
  assert.equal(canAutoSelect({ mode: 'unknown', automatic: '172.16.7.0/24' }), true)
  assert.equal(canAutoSelect(null), true)
  const choices = [{ cidr: '192.168.2.0/24', source: 'br0' }, { cidr: '10.2.1.0/24', source: 'eth2' }, { cidr: '8.8.8.8' }]
  assert.deepEqual(scanHints([{ ip: '10.2.1.99' }], 'nas.example', choices, '192.168.2.0/24'), [
    { cidr: '192.168.2.0/24', source: '上次扫描' },
    { cidr: '10.2.1.0/24', source: 'eth2' }
  ])
})

test('custom login can only go to a single explicit private endpoint', () => {
  const options = { automatic: false, input: '192.168.31.25/32', port: 8080, timeout: 800, user: 'operator', password: ' test fixture ' }
  assert.deepEqual(scanPayload(options), {
    cidr: '192.168.31.25', port: 8080, timeout_ms: 800, user: 'operator', password: ' test fixture '
  })
  for (const override of [{ automatic: true }, { input: '192.168.31.0/24' }, { input: '192.168.31.1/31' },
    { input: '192.168.31.1/255.255.255.254' }, { input: 'example.com' }, { input: '::1' },
    { input: '' }, { user: ' ' }, { password: ' \t ' }, { password: '' }]) {
    assert.equal(scanPayload({ ...options, ...override }), null)
  }
})

test('empty device credentials are omitted, port and timeout must be integers in range', () => {
  const base = { automatic: true, input: '', port: 80, timeout: 600, user: '', password: '' }
  assert.deepEqual(scanPayload(base), { port: 80, timeout_ms: 600 })
  assert.deepEqual(scanPayload(base, { automatic: '10.0.20.0/24' }), { port: 80, timeout_ms: 600, cidr: '10.0.20.0/24' })
  assert.equal(scanPayload(base, { automatic: null }), null)
  assert.deepEqual(scanPayload({ ...base, automatic: false, input: '192.168.0.6/24' }),
    { cidr: '192.168.0.0/24', port: 80, timeout_ms: 600 })
  for (const override of [{ port: 0 }, { port: 65536 }, { port: 80.5 }, { timeout: 49 }, { timeout: 2001 }, { timeout: 123.5 }]) {
    assert.equal(scanPayload({ ...base, ...override }), null)
  }
  for (const [port, timeout] of [[1, 50], [65535, 2000]]) {
    assert.deepEqual(scanPayload({ ...base, port, timeout }), { port, timeout_ms: timeout })
  }
})

test('session remembers one validated range only, and can be cleared or disabled', () => {
  const values = new Map()
  globalThis.sessionStorage = {
    setItem: (key, value) => values.set(key, value),
    getItem: key => values.get(key),
    removeItem: key => values.delete(key)
  }
  try {
    rememberRange('192.168.10.12/32')
    rememberRange({ cidr: '192.168.10.20', user: 'operator', password: 'test' })
    rememberRange('192.168.10.12?password=test')
    assert.deepEqual([...values.values()], ['192.168.10.12'])
    assert.equal(previousRange(), '192.168.10.12')
    rememberRange(null)
    assert.equal(previousRange(), '')
    assert.equal(values.size, 0)
  } finally {
    delete globalThis.sessionStorage
  }
  rememberRange('192.168.10.0/24')
  assert.equal(previousRange(), '')
})

test('failure reasons use server counts, distinguish failed saves and tolerate legacy status', () => {
  const status = { probed: 10, total: 12, found: 1, failed: 9, save_failed: 1, failure_reasons: {
    auth_failed: 2, timeout: 1, unreachable: 3, unrecognized: 2, other: 1, debug: 'ignored'
  } }
  assert.equal(scanReasons(status), '认证失败 2，超时 1，无法连接 3，未识别为板子 2，其他 1')
  assert.equal(scanSummary(status), '已探测 10/12，发现 1 台，入库失败 1 台，未发现板子的地址 9 个')
  assert.equal(scanReasons({ failed: 22 }), '')
  assert.equal(scanReasons({ failure_reasons: { timeout: 0, unreachable: -1, other: 'bad value' } }), '')
  assert.equal(scanSummary({ scanned: 1, total_ips: 1, found: 1 }), '已探测 1/1，发现 1 台')
})
