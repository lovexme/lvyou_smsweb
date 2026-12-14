<script setup>
import { ref, computed, watch, onMounted, onUnmounted } from 'vue'
import { useRouter, useRoute } from 'vue-router'
import { useAuthStore, useDevicesStore } from '../stores'
import { api } from '../api/client'
import { useTheme } from '../composables/useTheme'
import { registerSessionReset } from '../utils/sessionReset'
import AppHeader from '../components/AppHeader.vue'
import BackupPanel from '../components/BackupPanel.vue'
import TaskPanel from '../components/TaskPanel.vue'

const { isDark, toggleTheme } = useTheme()
const auth = useAuthStore(), devices = useDevicesStore()
const route = useRoute(), router = useRouter()
const tabs = { overview: '运行概览', alerts: '设备告警', tasks: '批量任务', backups: '配置备份' }
const tab = computed(() => Object.hasOwn(tabs, route.query.tab) ? route.query.tab : 'overview')
const busy = ref(false), report = ref(null), error = ref('')
const metric = ref('incoming'), filter = ref('all'), page = ref(1)
const metrics = { incoming:'收件', outgoing:'发送记录', failed:'发送失败', delivered:'确认送达', calls:'通话', online:'在线率', signal:'信号' }
const percent = computed(()=>['signal','online'].includes(metric.value))
const series = computed(()=>(report.value?.days || []).map(d=>({
  key:new Date((d.day+28800)*1000).toISOString().slice(5,10).replace('-','/'),
  value:d[metric.value] ?? null
})))
const maxValue = computed(()=>percent.value ? 100 : Math.max(1,...series.value.map(d=>d.value)))
const sum = key => report.value.days.reduce((total,d)=>total+d[key],0)
const alerts = computed(()=>(report.value?.warnings || []).filter(a=>
  filter.value==='all' || (filter.value==='offline' ? !a.online : a.issues.some(i=>i.startsWith('SIM')))))
const pages = computed(()=>Math.max(1,Math.ceil(alerts.value.length/15)))
watch(pages,n=> { page.value=Math.min(n,page.value) })
watch(filter,()=> { page.value=1 })
function viewDevice(item) {
  devices.groupFilter='all'
  devices.searchText=item.name
  devices.devicesPage=1
  router.push('/dashboard')
}
let seq=0, timer
function clear(){ seq++; clearInterval(timer); report.value=null; busy.value=false }
const unregister=registerSessionReset(clear)
async function load(){
  if(busy.value || auth.status!=='authed')return
  const ticket=++seq
  busy.value=true
  try {
    const {data}=await api.get('/api/operations')
    if(ticket!==seq)return
    if(!data.ok || !Array.isArray(data.days))throw Error()
    report.value=data
    error.value=''
  }catch{
    if(ticket===seq)error.value='统计加载失败。请刷新重试，已有数据保留上次结果。'
  }finally{if(ticket===seq)busy.value=false}
}
function resume(){ if(!document.hidden)load() }
onMounted(()=>{ load(); timer=setInterval(resume,20000); document.addEventListener('visibilitychange',resume) })
onUnmounted(()=>{clear();unregister();document.removeEventListener('visibilitychange',resume)})
async function logout(){ await auth.logout(true); router.push('/login') }
const fmt=ts=>ts ? new Date(ts*1000).toLocaleString('zh-CN',{hour12:false}) : '暂无记录'
</script>

<template>
  <div class="page-shell">
    <AppHeader :show-scan="false" :loading="busy" :is-dark="isDark" @refresh="load"
      @open-settings="router.push('/settings')" @toggle-theme="toggleTheme" @logout="logout" />
    <nav class="tab-bar ops-tabs" aria-label="运维">
      <router-link v-for="(name,key) in tabs" :key="key" :to="{path:'/operations',query:{tab:key}}"
        class="tab-btn" :class="{active:key===tab}">
        {{ name }}<span class="dot" v-if="key==='alerts' && report?.warnings.length"> {{ report.warnings.length }}</span>
      </router-link>
    </nav>
    <TaskPanel v-if="tab==='tasks'"/>
    <BackupPanel v-else-if="tab==='backups'"/>
    <template v-else>
      <div v-if="error" class="ops-note" role="alert">{{ error }}</div>
      <div class="ops-note" v-if="!report && busy">正在读取运维数据…</div>
      <template v-if="report">
        <section class="ops-grid">
          <router-link to="/dashboard"><span>当前在线 / 总设备</span><strong>{{ report.online }} / {{ report.total }}</strong></router-link>
          <router-link to="/operations?tab=alerts"><span>告警设备</span><strong :class="{dot:report.warnings.length}">{{ report.warnings.length }}</strong></router-link>
          <router-link to="/inbox"><span>近 7 日收件</span><strong>{{ sum('incoming') }}</strong></router-link>
          <div><span>近 7 日发送失败率</span><strong>{{ sum('outgoing') ? (100*sum('failed')/sum('outgoing')).toFixed(1)+'%' : '—' }}</strong></div>
        </section>
        <section class="ops-card" v-if="tab==='overview'">
          <div class="ops-head"><h2>近 7 日趋势</h2>
            <select v-model="metric" class="filter-select" aria-label="统计指标">
              <option v-for="(label,key) in metrics" :key="key" :value="key">{{ label }}</option>
            </select>
          </div>
          <div class="ops-bars" :aria-label="metrics[metric]">
            <div v-for="p in series" :key="p.key">
              <b>{{ p.value===null ? '—' : p.value+(percent?'%':'') }}</b>
              <div class="ops-track"><i :style="{height:(100*p.value/maxValue)+'%'}"></i></div>
              <span>{{p.key}}</span>
            </div>
          </div>
          <p>按 UTC+8 自然日统计。收件按入箱时间，发送按创建日和最新状态，失败率为失败数除以发送记录总数。通话按开始时间统计。</p>
          <p>每 5 分钟汇总一次数据库记录，保留 31 天。在线率按在线设备样本占比计算，信号取在线设备正常卡槽的最近信号均值。无样本显示 —。</p>
        </section>
        <section v-else class="ops-card">
          <div class="ops-head"><h2>当前告警</h2>
            <select class="filter-select" aria-label="告警类型" v-model="filter">
              <option value="all">全部</option><option value="offline">离线</option><option value="sim">SIM 异常</option>
            </select>
          </div>
          <p>超过 {{report.window}} 秒没有活动记录即标记离线。SIM 状态取最近上报，信号低于 20% 时提示。未插卡的备用卡槽也会列出。</p>
          <p v-if="!alerts.length">没有符合条件的告警</p>
          <div class="ops-row" v-for="a in alerts.slice((page-1)*15,page*15)" :key="a.id">
            <div><strong>{{a.name}} · #{{a.id}}</strong><p>最近活动 {{fmt(a.last)}}</p></div>
            <span>{{a.issues.join(' / ')}}</span>
            <button class="toolbar-btn" @click="viewDevice(a)">查看设备</button>
          </div>
          <div v-if="pages>1" class="ops-head"><button class="toolbar-btn" :disabled="page<=1" @click="page--">上一页</button>{{page}} / {{pages}}<button class="toolbar-btn" :disabled="page>=pages" @click="page++">下一页</button></div>
        </section>
        <p class="ops-note">更新于 {{ fmt(report.ts) }} · 本页可见时每 20 秒刷新</p>
      </template>
    </template>
  </div>
</template>
<style scoped>
.ops-tabs{display:flex;flex-wrap:wrap;gap:4px}.ops-tabs .tab-btn{flex:1 1 auto;text-decoration:none;text-align:center;padding:11px 8px}
.ops-grid{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:14px;margin:18px 0}
.ops-grid>* , .ops-card{display:block;background:var(--bg-card);border:1px solid var(--border-light);border-radius:var(--radius-lg);padding:20px;text-decoration:none;color:var(--text-primary)}
.ops-grid a:hover{border-color:var(--primary)}.ops-grid strong{display:block;margin-top:8px;font-size:25px;font-variant-numeric:tabular-nums}
.ops-grid span,.ops-card p,.ops-note{font-size:13px;color:var(--text-secondary);line-height:1.7}.ops-card p,.ops-note{margin-top:10px}
.ops-head,.ops-row{display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap}.ops-head h2{font-size:18px}
.ops-row{padding:16px 0;border-top:1px solid var(--border-light);margin-top:10px;font-size:14px;overflow-wrap:anywhere}
.ops-row p{margin:3px 0}.ops-row>span{flex:1 1 160px}.dot,.ops-row>span{color:var(--warning)}
.ops-bars{display:grid;grid-template-columns:repeat(7,minmax(0,1fr));text-align:center;gap:6px;margin:22px 0;font-size:13px}
.ops-bars span{color:var(--text-secondary)}.ops-bars b{font-weight:600;overflow-wrap:anywhere;display:block}
.ops-bars>div{display:flex;flex-direction:column;justify-content:flex-end;min-width:0}
.ops-track{background:var(--bg-input);margin:8px auto;height:146px;border-radius:6px;width:68%;display:flex;align-items:flex-end;overflow:hidden}
.ops-track i{display:block;width:100%;background:var(--primary);border-radius:5px 5px 0 0}
@media(max-width:760px){.ops-grid{grid-template-columns:repeat(2,minmax(0,1fr));gap:9px}.ops-grid>*,.ops-card{padding:12px}.ops-bars{gap:2px;font-size:11px}.ops-tabs .tab-btn{font-size:13px;padding:10px 5px}.ops-grid span{font-size:12px}}
</style>
