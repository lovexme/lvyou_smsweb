<script setup>
import { ref, computed, watch, onMounted, onUnmounted } from 'vue'
import { useRouter, useRoute } from 'vue-router'
import { useAuthStore } from '../stores'
import { api } from '../api/client'
import { useTheme } from '../composables/useTheme'
import { registerSessionReset } from '../utils/sessionReset'
import { useLayout } from '../composables/useLayout'
import DeskIcon from '../components/DeskIcon.vue'
import LayoutPicker from '../components/LayoutPicker.vue'
import AppHeader from '../components/AppHeader.vue'
import BackupPanel from '../components/BackupPanel.vue'
import DatabasePanel from '../components/DatabasePanel.vue'
import WorkbenchPanel from '../components/WorkbenchPanel.vue'
import TaskPanel from '../components/TaskPanel.vue'

const layout = useLayout()
const { isDark, toggleTheme } = useTheme()
const auth = useAuthStore()
const unread = ref(null)
const route = useRoute(), router = useRouter()
const tabs = { overview: '运行概览', alerts: '设备告警', tasks: '批量任务', backups: '配置备份', database:'数据库备份', timeline:'设备时间线' }
const tab = computed(() => Object.hasOwn(tabs, route.query.tab) ? route.query.tab : 'overview')
const modernHome = computed(() => layout.mode === 'modern' && tab.value === 'overview')
const editing = ref(false)
const menu = ref(null)
function dismiss(event) {
  if (menu.value && !menu.value.contains(event.target)) menu.value.open=false
}
onMounted(()=>document.addEventListener('click',dismiss))
onUnmounted(()=>document.removeEventListener('click',dismiss))
const details = ref(false)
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
watch(()=>[route.query.tab,route.query.filter],()=>{
  filter.value = ['offline','sim'].includes(route.query.filter) ? route.query.filter : 'all'
},{immediate:true})
function viewDevice(item) {
  router.push({ path:'/dashboard', query:{deviceId:item.id} })
}
const deviceId=ref(0), notice=ref(''), notify=ref(false), notifyHelp=ref('')
const deviceNames=computed(()=>new Map((report.value?.devices || []).map(d=>[d.id,d.name])))
const history=computed(()=>(report.value?.history||[]).filter(d=>!deviceId.value || deviceId.value===d.id))
const points=computed(()=>deviceId.value ? history.value.slice(0,24).reverse() : [])
async function toggleNotify(){
  notifyHelp.value=''
  if(notify.value){notify.value=false;return}
  try{
    if(!window.isSecureContext || !window.Notification) throw Error()
    notify.value=await Notification.requestPermission()==='granted'
    if(!notify.value)notifyHelp.value='未获得通知权限，继续使用站内提醒。'
  }catch{ notifyHelp.value='浏览器通知不可用，请使用支持通知的 HTTPS 页面。' }
}
function announce(next){
  const prev=report.value?.devices
  if(!prev)return
  const states=new Map(prev.map(d=>[d.id,d.online]))
  const changes=(next.devices||[]).filter(d=>states.has(d.id)&&states.get(d.id)!==d.online)
  if(!changes.length)return
  const body=changes.slice(0,3).map(d=>d.name+' #'+d.id+(d.online?' 恢复在线':' 离线')).join('、')
       +(changes.length>3?' 等 '+changes.length+' 台设备状态变化':'')
  notice.value=fmt(next.ts)+' · '+body
  if(notify.value){
    try{new Notification('设备状态变化',{body,tag:'ops-device-change'})}
    catch{notify.value=false;notifyHelp.value='浏览器通知失败，继续使用站内提醒。'}
  }
}
function openTimeline(id){
  deviceId.value=id
  router.push({path:'/operations',query:{tab:'timeline'}})
}
watch(deviceId,()=>{
  seq++
  busy.value=false
  if(report.value)report.value.history=[]
  load()
})
let seq=0, timer
function clear(){ seq++; clearInterval(timer); report.value=null; busy.value=false }
const unregister=registerSessionReset(clear)
async function load(){
  if(busy.value || auth.status!=='authed')return
  const ticket=++seq
  busy.value=true
  try {
    const {data}=await api.get('/api/operations',{params:deviceId.value?{device_id:deviceId.value}:{}})
    if(ticket!==seq)return
    if(!data.ok || !Array.isArray(data.days))throw Error()
    announce(data)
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
  <div class="page-shell" :class="{home:modernHome}">
    <AppHeader :show-scan="false" :loading="busy" @unread="unread=$event" :is-dark="isDark" @refresh="load"
      @open-settings="router.push('/settings')" @toggle-theme="toggleTheme" @logout="logout">
      <template v-if="modernHome" #default>
        <header class="desk-head">
          <h1>工作台</h1>
          <button v-if="report" :aria-expanded="editing" :aria-label="editing?'完成':'自定义工作台'" @click="editing=!editing">
            <DeskIcon name="edit"/><span>{{editing?'完成':'自定义'}}</span>
          </button>
          <router-link to="/operations?tab=alerts" aria-label="设备告警" title="设备告警">
            <DeskIcon name="alerts"/><i v-if="report?.warnings.length"/>
          </router-link>
          <details ref="menu" @keydown.esc="menu.open=false">
            <summary aria-label="更多操作" title="更多操作"><DeskIcon name="more"/></summary>
            <div class="desk-menu" @click="menu.open=false">
              <LayoutPicker/>
              <button @click="toggleTheme">{{isDark?'浅色':'深色'}}模式</button>
              <button :disabled="busy" @click="load">刷新数据</button>
              <router-link v-for="(name,key) in tabs" :key="key" v-show="key!=='overview'" :to="{path:'/operations',query:{tab:key}}">{{name}}</router-link>
              <router-link to="/events?tab=calls">通话中心</router-link>
              <router-link to="/push-setup">推送接入</router-link>
              <router-link to="/settings">设置</router-link>
              <button class="header-btn logout" @click="logout">退出</button>
            </div>
          </details>
        </header>
      </template>
    </AppHeader>
    <nav v-if="!modernHome" class="tab-bar ops-tabs" aria-label="运维">
      <router-link v-for="(name,key) in tabs" :key="key" :to="{path:'/operations',query:{tab:key}}"
        class="tab-btn" :class="{active:key===tab}">
        {{ name }}<span class="dot" v-if="key==='alerts' && report?.warnings.length"> {{ report.warnings.length }}</span>
      </router-link>
    </nav>
    <div v-if="notice" class="ops-row" role="status">
      <span>{{ notice }}</span><button class="toolbar-btn" @click="notice=''">关闭</button>
    </div>
    <TaskPanel v-if="tab==='tasks'"/>
    <DatabasePanel v-else-if="tab==='database'"/>
    <BackupPanel v-else-if="tab==='backups'"/>
    <template v-else>
      <div v-if="error" class="ops-note" role="alert">{{ error }}</div>
      <div class="ops-note" v-if="!report && busy">正在读取运维数据…</div>
      <template v-if="report">
        <template v-if="modernHome">
          <WorkbenchPanel :editing="editing" :report="report" :unread="unread"/>
          <button type="button" class="toolbar-btn" :aria-expanded="details" @click="details=!details">
            {{ details ? '收起统计明细' : '展开统计明细 · 送达、失败率、通话、在线率与信号' }}
          </button>
        </template>
        <section v-if="!modernHome || details" class="ops-grid">
          <router-link to="/dashboard"><span>当前在线 / 总设备</span><strong>{{ report.online }} / {{ report.total }}</strong></router-link>
          <router-link to="/operations?tab=alerts"><span>告警设备</span><strong :class="{dot:report.warnings.length}">{{ report.warnings.length }}</strong></router-link>
          <router-link to="/inbox"><span>近 7 日收件</span><strong>{{ sum('incoming') }}</strong></router-link>
          <div><span>近 7 日发送失败率</span><strong>{{ sum('outgoing') ? (100*sum('failed')/sum('outgoing')).toFixed(1)+'%' : '—' }}</strong></div>
        </section>
        <section class="ops-card" v-if="tab==='overview' && (!modernHome || details)">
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
        <section v-else-if="tab==='timeline'" class="ops-card">
          <div class="ops-head"><h2>状态变化</h2>
            <select class="filter-select" aria-label="筛选时间线设备" v-model="deviceId" style="max-width:100%">
              <option :value="0">全部设备</option>
              <option v-for="d in report.devices" :key="d.id" :value="d.id">{{d.name}} · #{{d.id}}</option>
            </select>
          </div>
          <p>每 5 分钟采样，保留 31 天，显示最近 100 条变化。时间为采样时刻，间隔内的短暂变化可能未记录。选择设备可查看信号趋势。</p>
          <template v-if="points.length">
            <p>最近 {{points.length}} 次变化时的正常卡槽平均信号，按时间从早到晚排列，灰色表示没有样本。</p>
            <div class="trend">
              <div v-for="point in points" :key="point.ts" class="ops-track" :title="fmt(point.ts)+' · '+(point.signal==null?'—':point.signal+'%')">
                <i v-if="point.signal!=null" :style="{height:Math.max(2,point.signal)+'%'}"></i>
              </div>
            </div>
            <div class="ops-head"><p>{{fmt(points[0].ts)}}</p><p>{{fmt(points.at(-1).ts)}}</p></div>
          </template>
          <p v-if="!history.length">{{busy?'正在加载…':'暂无记录，请等待采样。'}}</p>
          <div v-for="d in history" class="ops-row" :key="d.id+'-'+d.ts">
            <div><strong>{{deviceNames.get(d.id)}} · #{{ d.id }}</strong><p>{{fmt(d.ts)}}</p></div>
            <div>{{d.change}} · {{d.online?'在线':'离线'}} · 信号 {{d.signal==null?'—':d.signal+'%'}}<p v-if="d.issues">{{d.issues}}</p></div>
          </div>
        </section>
        <section v-else-if="tab==='alerts'" class="ops-card">
          <div class="ops-head"><h2>当前告警</h2>
            <select class="filter-select" aria-label="告警类型" v-model="filter">
              <option value="all">全部</option><option value="offline">离线</option><option value="sim">SIM 异常</option>
            </select>
          </div>
          <p>超过 {{report.window}} 秒没有活动记录即标记离线。SIM 状态取最近上报，信号低于 20% 时提示。未插卡的备用卡槽也会列出。</p>
          <div class="ops-head">
            <p>运维页可见时自动提醒离线和恢复在线。浏览器通知仅本次停留有效。</p>
            <button class="toolbar-btn" @click="toggleNotify">{{notify?'关闭':'开启'}}浏览器通知</button>
          </div>
          <p v-if="notifyHelp" role="status">{{notifyHelp}}</p>
          <p v-if="!alerts.length">没有符合条件的告警</p>
          <div class="ops-row" v-for="a in alerts.slice((page-1)*15,page*15)" :key="a.id">
            <div><strong>{{a.name}} · #{{a.id}}</strong><p>最近活动 {{fmt(a.last)}}</p></div>
            <span>{{a.issues.join(' / ')}}</span>
            <button class="toolbar-btn" @click="openTimeline(a.id)">时间线</button>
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
button[aria-expanded]{white-space:normal}
.trend{display:flex;gap:4px}.trend .ops-track{flex:1;max-width:44px;height:96px;margin:10px 0}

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

.desk-head {display:flex;align-items:center;gap:10px;margin-bottom:24px}
.desk-head h1 {font-size:26px;margin-right:auto}
.desk-head details,.desk-head>a {position:relative}
.desk-head>button,.desk-head>a,.desk-head summary {
  display:flex;align-items:center;justify-content:center;gap:8px;height:42px;min-width:42px;
  border-radius:10px;background:var(--bg-card);border:1px solid var(--border);cursor:pointer;
  color:var(--text-primary);font:inherit;font-size:14px
}
.desk-head>button {padding:0 13px}
.desk-head summary::-webkit-details-marker {display:none}
.desk-head i {position:absolute;right:10px;top:9px;background:#ff8840;width:7px;height:7px;border-radius:50%}
.desk-menu {position:absolute;right:0;top:50px;z-index:25;display:grid;gap:2px;min-width:185px;
  padding:12px;border-radius:14px;border:1px solid var(--border);background:var(--bg-card);
  box-shadow:0 10px 36px #102f2c20;max-height:calc(100dvh - 192px);overflow:auto}
.desk-menu>a,.desk-menu>button {color:var(--text-primary);text-decoration:none;cursor:pointer;
  font:inherit;font-size:14px;background:none;border:0;text-align:left;padding:9px;border-radius:8px}
.desk-head :is(a,button,summary):hover,.desk-head>button[aria-expanded=true] {background:var(--primary-glow);color:var(--primary)}
@media(min-width:781px){
  .app .home {padding:28px clamp(22px,3.6vw,54px) 48px}
}
@media(max-width:580px){
  .desk-head {margin:5px 0 18px;gap:7px}
  .desk-head h1 {font-size:23px}
  .desk-head>button {padding:0 9px}
}
</style>
