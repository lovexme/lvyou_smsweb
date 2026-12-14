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
    <p v-if="error" class="failure" role="alert">{{ error }}</p>
    <p v-if="notice" role="status">{{ notice }}</p>
    <p v-if="deviceId && !busy && !error && !confirmed">设备身份未确认，暂时不能备份或恢复。</p>
    <p v-else-if="deviceId && !busy && !error && !rows.length">尚无备份。手动备份和配置写入前的版本将显示在这里。</p>
    <ul>
      <li v-for="r in rows" :key="r.id">
        <div>
          <strong>#{{ r.id }} · {{ kind(r) }}</strong>
          <p>{{ time(r) }} {{ r.restorable ? '' : '· 设备身份不匹配或旧版快照' }}</p>
        </div>
        <button class="toolbar-btn" :disabled="busy || !r.restorable" @click="run(r)">恢复此版本</button>
      </li>
    </ul>
    <button v-if="more" class="toolbar-btn" :disabled="!!busy" @click="load(true)">更早的版本</button>
  </section>
</template>
<script setup>
import { onMounted, ref } from 'vue'
import { api, errText } from '../api/client'
import { fetchDevicesPage } from '../api/endpoints'
import { useDialogStore } from '../stores'

const dialog = useDialogStore()
const devices = ref([]), deviceId = ref(0), rows = ref([])
const page = ref(1), pages = ref(0), q = ref(''), more = ref(false)
const busy = ref(''), error = ref(''), notice = ref(''), confirmed = ref(false)
const label = d => [d.alias || d.devId, d.ip].filter(Boolean).join(' · ')
const time = r => new Date(r.ts * 1000).toLocaleString('zh-CN', { hour12: false })
const kind = r => ({manual:'手动备份', restore:'恢复前自动备份', write:'写入前自动备份'})[r.kind]
const post = (action, args) => api.post('/api/config/backups/' + action,
  { device_id: deviceId.value, ...args }, { timeout: 120000 }).then(resp => resp.data)

async function search(n) {
  if (busy.value) return
  busy.value = '正在查找设备…'
  error.value = notice.value = ''
  try {
    const data = await fetchDevicesPage({ page:n, pageSize:50, q:q.value.trim() })
    devices.value = data.items
    pages.value = data.pages
    page.value = data.page
    deviceId.value = 0
    rows.value = []
    more.value = confirmed.value = false
  } catch (e) {
    error.value = errText(e, '设备列表加载失败')
  } finally { busy.value = '' }
}

function changeDevice() {
  notice.value = ''
  load(false)
}

async function load(append) {
  error.value = ''
  if (!append) {
    rows.value = []
    more.value = confirmed.value = false
  }
  if (!deviceId.value) return
  busy.value = '正在读取版本…'
  try {
    const data = await post('list', append ? { before:rows.value.at(-1).id } : {})
    rows.value = [...rows.value, ...data.items]
    confirmed.value = data.confirmed
    more.value = data.more
  } catch (e) {
    error.value = errText(e, '读取版本失败，请刷新')
  } finally { busy.value = '' }
}

async function run(row) {
  if (busy.value || !confirmed.value) return
  busy.value = '等待确认…'
  notice.value = error.value = ''
  try {
    if (row) {
      const device = devices.value.find(d => d.id === deviceId.value)
      if (!await dialog.confirm({
        title:'恢复配置 #' + row.id + '？', danger:true, confirmText:'确认恢复',
        message:label(device) + ' 将恢复至 ' + time(row) + ' 的配置。当前配置会先备份。网络和消息转发设置可能改变，设备可能离线。'
      })) return
    }
    busy.value = row ? '正在恢复并回读验证…' : '正在读取并备份配置…'
    const result = row ? await post('restore', { snapshot_id:row.id, confirm:true }) : await post('create', {})
    notice.value = !row ? '已保存版本 #' + result.snapshot_id
      : result.changed ? '已恢复并验证。恢复前的版本为 #' + result.snapshot_id : '配置相同，无需恢复。'
    await load(false)
  } catch (e) {
    const msg = errText(e, '操作结果未确认，请刷新版本并核对设备配置')
    if (row && e.response?.status === 502) await load(false)
    error.value = msg
  } finally { busy.value = '' }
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
.failure {color:var(--danger)}
</style>
