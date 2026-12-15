<script setup>
import { onMounted, ref } from 'vue'
import { api } from '../api/client'

const data = ref(null), hours = ref(0), keep = ref(7)
const busy = ref(false), error = ref(''), message = ref('')
const fmt = ts => new Date(Number(ts)*1000).toLocaleString('zh-CN',{hour12:false})
async function run(action='list') {
  if (busy.value) return
  busy.value=true
  error.value=message.value=''
  try {
    const url='/api/database'
    const result=action==='save'
      ? await api.post(url+'/policy',{hours:hours.value,keep:keep.value})
      : action==='create' ? await api.post(url,{}, {timeout:300000}) : await api.get(url)
    data.value=result.data
    hours.value=data.value.policy.hours
    keep.value=data.value.policy.keep
    if(action==='create') message.value='已完成备份并通过 SQLite 快速检查。'
    if(action==='save') message.value='已保存。服务每分钟检查一次是否需要备份。'
  } catch(e) {
    error.value=e.response?.data?.detail || '未获得操作结果，请刷新列表核对。'
  } finally { busy.value=false }
}
onMounted(()=>run())
</script>
<template>
  <section class="db-panel">
    <div class="bar"><h2>数据库备份</h2>
      <button class="toolbar-btn" :disabled="busy" @click="run()">刷新列表</button>
      <button class="btn-confirm" :disabled="busy || !data" @click="run('create')">立即备份</button>
    </div>
    <p>整库快照包含设备、短信、账户及配置。文件保存在服务器，请限制访问并定期复制到异地。整库恢复需停服，操作见升级说明。</p>
    <p v-if="error" class="failure" role="alert">{{error}}</p>
    <p v-else role="status">{{busy?'正在处理，请稍候…':message}}</p>
    <template v-if="data">
      <p>保存位置 <code>{{data.directory}}</code></p>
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
      <div v-for="row in data.items" :key="row.name" class="bar entry">
        <b>{{row.auto?'自动':'手动'}}</b><span>{{fmt(row.ts)}}</span>
        <code>{{row.name}}</code><span>{{(row.size/1048576).toFixed(2)}} MB</span>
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
.failure{color:var(--danger,#dc4949)}.entry code{margin-right:auto}
</style>
