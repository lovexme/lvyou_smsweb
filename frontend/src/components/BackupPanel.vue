<template>
  <section class="backups">
    <h2>配置备份与恢复</h2>
    <p>选择一台设备查看版本。备份包含设备配置和消息模板，恢复前会自动备份当前版本。</p>
    <form class="pick" @submit.prevent="search(1)">
      <input v-model="q" class="search-input" placeholder="设备名称或 IP" aria-label="查找备份设备" :disabled="!!busy" />
      <button class="toolbar-btn" :disabled="!!busy">查找</button>
      <select class="filter-select" v-model="deviceId" :disabled="!!busy" aria-label="选择设备" @change="changeDevice">
        <option :value="0">{{ devices.length ? '请选择设备' : '未找到设备' }}</option>
        <option v-for="d in devices" :key="d.id" :value="d.id">{{ label(d) }}</option>
      </select>
      <template v-if="pages > 1">
        <button type="button" class="toolbar-btn" :disabled="busy || page===1" @click="search(page-1)">上一页</button>
        <span>{{ page }} / {{ pages }}</span>
        <button type="button" class="toolbar-btn" :disabled="busy || page>=pages" @click="search(page+1)">下一页</button>
      </template>
    </form>
    <div v-if="deviceId" class="pick">
      <button class="btn-confirm" :disabled="busy || !confirmed" @click="run()">备份当前配置</button>
      <button class="toolbar-btn" :disabled="!!busy" @click="changeDevice">刷新版本</button>
    </div>
    <p v-if="busy" role="status">{{ busy }}</p>
    <p v-if="!busy && !error && !devices.length" role="status">未找到设备，请检查搜索条件或先扫描设备。</p>
    <p v-if="error" class="failure" role="alert">{{ error }}</p>
    <p v-if="notice" role="status">{{ notice }}</p>
    <p v-if="deviceId && !busy && !error && !confirmed">设备身份未确认，暂时不能备份或恢复。</p>
    <p v-else-if="deviceId && !busy && !error && !rows.length">尚无备份。手动备份和配置写入前的版本将显示在这里。</p>
    <ul>
      <li v-for="r in rows" :key="r.id">
        <div>
          <strong>#{{ r.id }} · {{ kind(r) }}</strong>
          <p>{{ time(r) }} · {{ versionStatus(r) }} {{ r.restorable ? '' : '· 设备身份不匹配或旧版快照' }}</p>
        </div>
        <button class="toolbar-btn" :disabled="busy || !confirmed || !r.restorable" @click="compare(r)">对比当前配置</button>
        <div v-if="diff?.id === r.id" class="diff">
          <strong>{{ diff.changed ? '恢复后将发生以下变化' : '配置相同，无需恢复' }}</strong>
          <template v-if="diff.changed">
            <p>仅展示主配置字段名，字段值与模板正文均已隐藏。</p>
            <p v-for="(title,key) in changes" :key="key">{{ title }} · {{ diff[key].join('、') || '无' }}</p>
            <p :class="{failure:diff.templates==='removed'}">消息模板 · {{ templates[diff.templates] }}</p>
            <button class="btn-confirm" :disabled="!!busy || !confirmed" @click="run(r)">恢复版本 #{{ r.id }}</button>
          </template>
        </div>
      </li>
    </ul>
    <button v-if="more" class="toolbar-btn" :disabled="!!busy || !confirmed" @click="load(true)">更早的版本</button>
  </section>
</template>
<script setup>
import { formatTs } from '../utils/localTime'
import { onMounted, onUnmounted, ref } from 'vue'
import { api, errText } from '../api/client'
import { validateBackupAction } from '../utils/responseContracts'
import { fetchDevicesPage } from '../api/endpoints'
import { useDialogStore } from '../stores'
import { registerSessionReset } from '../utils/sessionReset'

const dialog = useDialogStore()
let generation = 0
const active = seq => generation === seq
const unregisterReset = registerSessionReset(() => {
  generation++
  loadedInstance = null
  diff.value = null
  devices.value = []
  deviceId.value = 0
  rows.value = []
  page.value = 1
  pages.value = 0
  q.value = ''
  more.value = confirmed.value = false
  busy.value = error.value = notice.value = ''
})
onUnmounted(() => { generation++; unregisterReset() })
const diff = ref(null)
let loadedInstance = null
const changes = { added:'新增', removed:'删除', modified:'修改' }
const templates = { added:'新增', removed:'将删除当前模板', modified:'替换', same:'无变化' }
const versionStatus = r => ({
  manual:'已备份', written_verified:'写入已验证', pending:'写入结果未确认',
  rolled_back:'已回滚', rollback_failed:'回滚失败，请核查', rollback_conflict:'回滚冲突，请核查'
})[r.status] || '状态未知'
async function compare(row) {
  if (busy.value || !confirmed.value || !row.restorable) return
  const seq = generation
  busy.value = '正在读取设备并比较配置…'
  error.value = notice.value = ''
  diff.value = null
  try {
    const data = await post('compare', { snapshot_id:row.id })
    if (!active(seq)) return
    diff.value = { ...data, id:row.id }
  } catch (e) {
    if (!active(seq)) return
    invalidateSelection(e)
    error.value = errText(e, '对比失败，请重试')
  } finally { if (active(seq)) busy.value = '' }
}
const devices = ref([]), deviceId = ref(0), rows = ref([])
const page = ref(1), pages = ref(0), q = ref(''), more = ref(false)
const busy = ref(''), error = ref(''), notice = ref(''), confirmed = ref(false)
const label = d => [d.alias || d.devId, d.ip].filter(Boolean).join(' · ')
const time = r => formatTs(r.ts)
const kind = r => ({manual:'手动备份', restore:'恢复前自动备份', write:'写入前自动备份'})[r.kind]
// The device list snapshot is authoritative for this selection, including
// when a background scan has replaced the row since this panel was opened.
const post = (action, args) => {
  const selected = devices.value.find(d => d.id === deviceId.value)
  if (!selected?.instance_id) return Promise.reject(new Error('缺少设备身份，请重新查找设备'))
  return api.post('/api/config/backups/' + action,
    { device_id: selected.id, expected_instance_id: selected.instance_id, ...args },
    { timeout: 120000 }).then(resp => validateBackupAction(action, resp.data, args.before))
}
function invalidateSelection(e) {
  if (e?.response?.status !== 409) return
  rows.value = []
  diff.value = null
  more.value = confirmed.value = false
  loadedInstance = null
}

async function search(n) {
  if (busy.value) return
  const seq = generation
  diff.value = null
  busy.value = '正在查找设备…'
  error.value = notice.value = ''
  try {
    const data = await fetchDevicesPage({ page:n, pageSize:50, q:q.value.trim() })
    if (!active(seq)) return
    devices.value = data.items
    pages.value = data.pages
    page.value = data.page
    deviceId.value = 0
    loadedInstance = null
    rows.value = []
    more.value = confirmed.value = false
  } catch (e) {
    if (active(seq)) error.value = errText(e, '设备列表加载失败')
  } finally { if (active(seq)) busy.value = '' }
}

function changeDevice() {
  notice.value = ''
  load(false)
}

async function load(append) {
  const seq = generation
  error.value = ''
  const selected = devices.value.find(d => d.id === deviceId.value)
  const identity = selected?.instance_id || null
  const same = identity !== null && loadedInstance === identity
  if (!append) {
    diff.value = null
    // Same-device refresh retains the last verified list but disables actions
    // until a valid envelope arrives. Never show another device's snapshots.
    if (!same) {
      rows.value = []
      more.value = false
    }
    confirmed.value = false
  }
  if (!deviceId.value) { loadedInstance = null; return }
  busy.value = '正在读取版本…'
  try {
    const data = await post('list', append ? { before:rows.value.at(-1).id } : {})
    if (!active(seq)) return
    if (!data.confirmed) diff.value = null
    rows.value = append ? [...rows.value, ...data.items] : data.items
    loadedInstance = identity
    confirmed.value = data.confirmed
    more.value = data.more
  } catch (e) {
    if (!active(seq)) return
    invalidateSelection(e)
    confirmed.value = false
    error.value = errText(e, '读取版本失败，请重新查找设备') +
      (rows.value.length ? '（暂时显示上次列表，操作已暂停）' : '')
  } finally { if (active(seq)) busy.value = '' }
}

async function run(row) {
  if (busy.value || !confirmed.value) return
  const seq = generation
  busy.value = '等待确认…'
  notice.value = error.value = ''
  try {
    if (row) {
      if (diff.value?.id !== row.id || !diff.value.revision || !diff.value.changed) return
      const device = devices.value.find(d => d.id === deviceId.value)
      if (!await dialog.confirm({
        title:'恢复配置 #' + row.id + '？', danger:true, confirmText:diff.value.templates === 'removed' ? '确认删除模板并恢复' : '确认恢复',
        message:label(device) + ' 将恢复至 ' + time(row) + ' 的配置。' + (diff.value.templates === 'removed' ? '当前消息模板将被删除。' : '') + '当前配置会先备份。网络和消息转发设置可能改变，设备可能离线。'
      })) return
    }
    if (!active(seq)) return
    busy.value = row ? '正在恢复并回读验证…' : '正在读取并备份配置…'
    const result = row ? await post('restore', { snapshot_id:row.id, confirm:true, revision:diff.value.revision }) : await post('create', {})
    if (!active(seq)) return
    notice.value = !row ? '已保存版本 #' + result.snapshot_id
      : result.changed ? '已恢复并验证。恢复前的版本为 #' + result.snapshot_id : '配置相同，无需恢复。'
    await load(false)
  } catch (e) {
    if (!active(seq)) return
    invalidateSelection(e)
    const msg = errText(e, '操作结果未确认，请刷新版本并核对设备配置')
    if (row && e.response?.status === 502) await load(false)
    if (!active(seq)) return
    const backup = e.response?.data?.snapshot_id
    diff.value = null
    error.value = msg + (backup ? '。恢复前版本 #' + backup : '')
  } finally { if (active(seq)) busy.value = '' }
}
onMounted(() => search(1))
</script>
<style scoped>
.backups {padding:var(--space-card);background:var(--bg-card);border:1px solid var(--border);border-radius:var(--radius-lg);color:var(--text-primary);min-width:0}
h2 {font-size:18px}
p {color:var(--text-secondary);font-size:13px;line-height:1.65;margin:6px 0}
.pick,li {display:flex;gap:10px;align-items:center;flex-wrap:wrap;margin:14px 0}
.pick input,.pick select {min-width:0;max-width:100%;flex:1 1 180px}
ul {list-style:none;padding:0}
li {justify-content:space-between;border-top:1px solid var(--border-light);padding-top:12px;font-size:14px}
.diff {flex:1 1 100%;min-width:0;overflow-wrap:anywhere;padding:12px;border:1px solid var(--border-light);border-radius:var(--radius-lg)}
.failure {color:var(--danger)}
</style>
