<script setup>
import { onMounted, onUnmounted, ref } from 'vue'
import { api, errText } from '../api/client'
import { databaseHealthLabels as healthLabels, validateDatabaseReport, validateDatabaseVerify, validateDatabaseCreate } from '../utils/responseContracts'
import { registerSessionReset } from '../utils/sessionReset'

const data = ref(null), hours = ref(0), keep = ref(7)
const stats = ref(null)
const busy = ref(false), error = ref(''), message = ref('')
const mb = bytes => (Number(bytes) / 1048576).toFixed(2) + ' MB'
async function loadStats() {
  try {
    const { data: report } = await api.get('/api/database/stats')
    if (report && report.ok === true && Number.isFinite(report.db_bytes) && Array.isArray(report.tables)) stats.value = report
  } catch {
    /* 统计失败不影响备份面板 */
  }
}
const fmt = ts => new Date(Number(ts)*1000).toLocaleString('zh-CN',{hour12:false})
let generation = 0
const unregister = registerSessionReset(() => { generation++; data.value = null; stats.value = null; busy.value = false; error.value = message.value = '' })
onUnmounted(() => { generation++; unregister() })
function healthLabel(row) { return healthLabels[row.health] || healthLabels.unchecked }
async function run(action='list', row=null) {
  if (busy.value) return
  const seq = generation
  busy.value=true
  error.value=message.value=''
  try {
    const url='/api/database'
    if (action==='verify') {
      const { data: checked } = await api.post(url+'/verify', { name: row.name }, { timeout:300000 })
      if (seq !== generation) return
      const validated = validateDatabaseVerify(checked, row.name)
      row.health = validated.health
      message.value = row.name + ' · ' + healthLabel(row)
      return
    }
    const result=action==='save'
      ? await api.post(url+'/policy',{hours:hours.value,keep:keep.value})
      : action==='create' ? await api.post(url,{}, {timeout:300000}) : await api.get(url)
    if (seq !== generation) return
    const validated = action==='create' ? validateDatabaseCreate(result.data, data.value) : validateDatabaseReport(result.data)
    if (action==='save' && (validated.policy_invalid || validated.policy.hours !== hours.value || validated.policy.keep !== keep.value)) throw new Error('保存策略结果未确认')
    const dirty = data.value && (hours.value !== data.value.policy.hours || keep.value !== data.value.policy.keep)
    data.value=validated
    if (!dirty || action==='save') {
      hours.value=data.value.policy.hours
      keep.value=data.value.policy.keep
    }
    if(action==='create') message.value='已完成备份并通过 SQLite 快速检查。'
    if(action==='save') message.value='已保存。服务每分钟检查一次是否需要备份。'
  } catch(e) {
    if (seq !== generation) return
    if (action==='verify') row.health='unchecked'
    error.value=errText(e, '未获得操作结果，请刷新列表核对。')
  } finally { if (seq === generation) busy.value=false }
}
onMounted(()=>{run();loadStats()})
</script>
<template>
  <section class="db-panel">
    <div class="bar"><h2>数据库备份</h2>
      <button class="toolbar-btn" :disabled="busy" @click="run();loadStats()">刷新列表</button>
      <button class="btn-confirm" :disabled="busy || !data" @click="run('create')">立即备份</button>
    </div>
    <p>整库快照包含设备、短信、账户及配置。文件保存在服务器，请限制访问并定期复制到异地。整库恢复需停服，操作见升级说明。</p>
    <div v-if="stats" class="db-stats">
      <h3>数据库空间</h3>
      <p>数据库文件 {{ mb(stats.db_bytes) }}，WAL {{ mb(stats.wal_bytes) }}，合计 {{ mb(stats.total_bytes) }}；{{ stats.table_count }} 张表共 {{ stats.total_rows }} 行。</p>
      <details>
        <summary>各表行数（按行数排序）</summary>
        <ul class="db-tables">
          <li v-for="t in stats.tables" :key="t.name"><code>{{ t.name }}</code><span>{{ t.rows }} 行</span></li>
        </ul>
      </details>
    </div>
    <p v-if="error" class="failure" role="alert">{{error}}</p>
    <p v-else role="status">{{busy?'正在处理，请稍候…':message}}</p>
    <template v-if="data">
      <p>保存位置 <code>{{data.directory}}</code></p>
      <p v-if="data.policy_invalid" class="failure" role="alert">已保存的策略无效，自动备份已暂停。请重新选择周期和保留份数后保存。</p>
      <form class="bar" @submit.prevent="run('save')">
        <label>自动备份
          <select class="filter-select" v-model.number="hours" :disabled="busy">
            <option :value="0">关闭</option><option :value="6">每 6 小时</option>
            <option :value="12">每 12 小时</option><option :value="24">每天</option><option :value="168">每周</option>
          </select>
        </label>
        <label>保留份数 <input type="number" v-model.number="keep" required min="1" max="90" :disabled="busy"></label>
        <button class="toolbar-btn" :disabled="busy">保存策略</button>
      </form>
      <p>仅在自动备份成功后清理超过份数的旧自动备份。手动备份一直保留，请留意可用空间。</p>
      <p class="failure" v-if="data.last_error">上次自动备份异常于 {{fmt(data.last_error)}}，请检查服务日志。</p>
      <h3>已有 {{data.total}} 份备份<span v-if="data.total>100"> · 最近 100 份</span></h3>
      <p v-if="data.items.length">列表显示本次服务运行期间的快速校验结果。重启或文件变化后可重新校验。恢复前请再次校验目标文件。</p>
      <div v-for="row in data.items" :key="row.name" class="bar entry">
        <b>{{row.auto?'自动':'手动'}}</b><span>{{fmt(row.ts)}}</span>
        <code>{{row.name}}</code><span>{{(row.size/1048576).toFixed(2)}} MB</span>
        <span class="health" :class="row.health">{{healthLabel(row)}}</span>
        <button class="toolbar-btn" :disabled="busy" :aria-label="'校验 ' + row.name" @click="run('verify',row)">校验</button>
      </div>
    </template>
  </section>
</template>
<style scoped>
.db-panel{background:var(--bg-card);color:var(--text-primary);border:1px solid var(--border-light);border-radius:var(--radius-lg);padding:clamp(14px,3vw,26px);margin-top:18px;overflow-wrap:anywhere}
.bar{display:flex;align-items:center;gap:12px;flex-wrap:wrap}
h2{margin:0 auto 0 0;font-size:19px}h3{font-size:16px;margin:22px 0 12px}
p{font-size:14px;line-height:1.7;margin:12px 0;color:var(--text-secondary)}
form,.entry{padding:16px 0;border-top:1px solid var(--border-light);font-size:14px}
label{display:flex;align-items:center;gap:8px}
input{padding:8px;border-radius:8px;color:inherit;background:var(--bg-card);border:1px solid var(--border-light);width:76px}
.health{font-size:13px;color:var(--text-secondary)}
.verified{color:var(--success,#15803d)}
.db-stats{margin:16px 0;padding:14px 16px;border:1px solid var(--border-light);border-radius:var(--radius-md);background:var(--bg-input)}
.db-stats h3{margin:0 0 6px}
.db-stats p{margin:6px 0}
.db-stats summary{cursor:pointer;font-size:13px;color:var(--text-secondary)}
.db-tables{list-style:none;margin:10px 0 0;padding:0;display:grid;grid-template-columns:repeat(auto-fill,minmax(190px,1fr));gap:6px 14px;font-size:13px}
.db-tables li{display:flex;justify-content:space-between;gap:8px;border-bottom:1px dashed var(--border-light);padding:2px 0}
.db-tables span{color:var(--text-secondary)}
.recoverable{color:var(--warning,#d97706)}.failure,.invalid,.unavailable{color:var(--danger,#dc4949)}.entry code{margin-right:auto}
</style>
