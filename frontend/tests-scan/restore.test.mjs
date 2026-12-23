import {test} from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {runInNewContext} from 'node:vm'

function harness() {
  const notices = []
  const timers = []
  let polls = 0
  let cancelCalls = 0
  const active = {scanId:'test-job',status:'running',cidr:'127.0.0.1/32'}
  const ctx = {
    defineStore: (_name, setup) => setup,
    ref: value => ({value}),
    useNoticeStore: () => ({set:(msg,type)=>notices.push({msg,type})}),
    useDevicesStore: () => ({refresh:async()=>true}),
    rememberRange:()=>{},
    scanReasons:()=>'',scanSummary:()=>'fixture',
    apiErrorText:(_,fallback)=>fallback,
    getActiveScan:async()=>({data:{ok:true,job:active}}),
    getScanStatus:async()=> {
      polls++
      if (polls<=5) throw new Error('network')
      return {data:{...active,status:'cancelled'}}
    },
    cancelScan:async id=>{ cancelCalls++; return {data:{ok:true,scanId:id,cancel_requested:true}} },
    startScan:async ()=>{throw {response:{status:409}}},
    setTimeout: (cb,delay)=>timers.push({cb,delay})
  }
  const source = readFileSync(new URL('../src/stores/scan.js',import.meta.url),'utf8')
  const start = source.indexOf('const POLL_INTERVAL_MS')
  const end = source.slice(start).replace('export const useScanStore','const useScanStore')
  runInNewContext(end+'\nthis.store=useScanStore()',ctx)
  return {store:ctx.store,notices,timers,get polls(){return polls},get cancelCalls(){return cancelCalls}}
}

test('restored scan survives five failed polls, remains cancellable and reaches terminal state', async () => {
  const fx = harness()
  assert.equal(await fx.store.restore(),true)
  assert.equal(fx.store.scanId.value,'test-job')
  for(let i=0;i<5;i++) {
    fx.timers.shift().cb()
    await new Promise(resolve=>setImmediate(resolve))
  }
  assert.equal(fx.polls,5)
  assert.equal(fx.store.scanning.value,true)
  assert.equal(fx.timers[0].delay,10000)
  assert.equal(await fx.store.cancel(),true)
  assert.equal(fx.cancelCalls,1)
  fx.timers.shift().cb()
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(fx.store.scanning.value,false)
  assert.equal(fx.store.scanStatus.value.status,'cancelled')
})

test('start conflict restores active server job, session reset stops polling', async () => {
  const fx=harness()
  assert.equal(await fx.store.start(),true)
  assert.equal(fx.store.scanId.value,'test-job')
  fx.store.reset()
  fx.timers.shift().cb()
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(fx.polls,0)
  assert.equal(fx.store.scanning.value,false)
  assert.equal(fx.store.scanId.value,'')
})
