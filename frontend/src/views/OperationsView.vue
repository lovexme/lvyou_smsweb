<script setup>
import { ref, computed, watch } from 'vue'
import { useRouter, useRoute } from 'vue-router'
import { useAuthStore } from '../stores'
import { storeToRefs } from 'pinia'
import { useTheme } from '../composables/useTheme'
import { useOperationsStore } from '../stores/operations'
import AppIcon from '../components/AppIcon.vue'
import AppHeader from '../components/AppHeader.vue'
import BackupPanel from '../components/BackupPanel.vue'
import DatabasePanel from '../components/DatabasePanel.vue'
import TaskPanel from '../components/TaskPanel.vue'
import { loadIgnoredEmptySlots, saveIgnoredEmptySlots, emptySlotOnly, ignoreAlert, restoreAlert, isIgnored } from '../utils/alertIgnore'

const { isDark, toggleTheme } = useTheme()
const auth = useAuthStore()
const route = useRoute(), router = useRouter()
const tabs = { overview: '运行概览', alerts: '设备告警', tasks: '批量任务', backups: '备份与恢复', timeline:'设备时间线' }
const tabIcons = { overview: 'chart', alerts: 'bell', tasks: 'tasks', backups: 'archive', timeline: 'clock' }
const tab = computed(() => route.query.tab === 'database' || Object.hasOwn(tabs, route.query.tab) ? route.query.tab : 'overview')
const navTab = computed(() => tab.value === 'database' ? 'backups' : tab.value)
// 任务、配置备份和数据库备份各有独立请求、忙状态及刷新按钮。
// 不用概览的刷新按钮冒充独立面板刷新。
const hasOverviewRefresh = computed(() => !['tasks', 'backups', 'database'].includes(tab.value))
const ops = useOperationsStore()
const { busy, report, error, notice, notify, notifyHelp, prompting } = storeToRefs(ops)
const { load, toggleNotify } = ops
// 统一备份入口：设备配置与系统数据库同页展示，顶部按钮只做定位与深链。
const backupFocus = ref(tab.value === 'database' ? 'database' : 'backups')
function focusBackup(key) {
  backupFocus.value = key
  if (route.query.tab !== key) router.replace({ path: '/operations', query: { ...route.query, tab: key } })
  const id = key === 'database' ? 'backup-database' : 'backup-config'
  const el = typeof document !== 'undefined' ? document.getElementById(id) : null
  if (el && el.scrollIntoView) el.scrollIntoView({ behavior: 'smooth', block: 'start' })
}
const deviceId = computed({ get: () => ops.deviceId, set: ops.selectDevice })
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
const ignoredSlots = ref(loadIgnoredEmptySlots())
const showIgnored = ref(false)
const hiddenIgnoredCount = computed(()=>alerts.value.filter(a=>isIgnored(ignoredSlots.value,a)).length)
const visibleAlerts = computed(()=>alerts.value.filter(a=>showIgnored.value || !isIgnored(ignoredSlots.value,a)))
function ignoreEmptySlot(alert) {
  ignoredSlots.value = ignoreAlert(ignoredSlots.value, alert)
  saveIgnoredEmptySlots(ignoredSlots.value)
}
function restoreEmptySlot(alert) {
  ignoredSlots.value = restoreAlert(ignoredSlots.value, alert)
  saveIgnoredEmptySlots(ignoredSlots.value)
}
const pages = computed(()=>Math.max(1,Math.ceil(visibleAlerts.value.length/15)))
watch(pages,n=> { page.value=Math.min(n,page.value) })
watch(filter,()=> { page.value=1 })
function viewDevice(item) {
  router.push({ path: '/dashboard', query: { deviceId: String(item.id) } })
}
const deviceNames=computed(()=>new Map((report.value?.devices || []).map(d=>[d.id,d.name])))
const history=computed(()=>(report.value?.history||[]).filter(d=>deviceId.value===-1 ? d.archived : !deviceId.value || deviceId.value===d.id))
const points=computed(()=>deviceId.value > 0 ? history.value.slice(0,24).reverse() : [])
function openTimeline(id){
  deviceId.value=id
  router.push({path:'/operations',query:{tab:'timeline'}})
}
async function logout(){ await auth.logout(true); router.push('/login') }
const fmt=ts=>ts ? new Date(ts*1000).toLocaleString('zh-CN',{hour12:false}) : '暂无记录'
</script>

<template>
  <div class="page-shell">
    <AppHeader :show-scan="false" :show-refresh="hasOverviewRefresh" :loading="busy" :is-dark="isDark" @refresh="load"
      @open-settings="router.push('/settings')" @toggle-theme="toggleTheme" @logout="logout" />
    <nav class="ops-tabs" aria-label="运维子导航">
      <router-link v-for="(name,key) in tabs" :key="key" :to="{path:'/operations',query:{tab:key}}"
        custom v-slot="{ href, navigate }">
        <a :href="href" class="ops-tab" :class="{active:key===navTab}"
          :aria-current="key===navTab ? 'page' : undefined"
          :aria-label="key==='alerts' && report?.warnings.length ? `${name}，${report.warnings.length} 台设备告警` : undefined"
          @click="navigate">
          <AppIcon :name="tabIcons[key]" :size="18" />
          <span class="ops-tab-label">{{ name }}</span>
          <span v-if="key==='alerts' && report?.warnings.length" class="ops-tab-badge"
            aria-hidden="true">
            {{ report.warnings.length > 99 ? '99+' : report.warnings.length }}
          </span>
        </a>
      </router-link>
    </nav>
    <nav v-if="navTab==='backups'" aria-label="备份类型" class="tab-bar">
      <button v-for="(label,key) in { backups: '设备配置', database: '系统数据库' }" :key="key" type="button"
        class="tab-btn" :class="{ active: backupFocus===key }" @click="focusBackup(key)">{{ label }}</button>
    </nav>
    <div v-if="notice" class="ops-row" role="status">
      <span>{{ notice }}</span><button class="toolbar-btn" @click="notice=''">关闭</button>
    </div>
    <TaskPanel v-if="tab==='tasks'"/>
    <div v-else-if="navTab==='backups'" class="backup-hub">
      <section id="backup-config" aria-label="设备配置备份"><BackupPanel/></section>
      <section id="backup-database" aria-label="系统数据库备份"><DatabasePanel/></section>
    </div>
    <template v-else>
      <div v-if="error" class="list-error" role="alert">{{ error }}</div>
      <div class="ops-note" role="status" v-if="!report && busy">正在读取运维数据…</div>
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
        <section v-else-if="tab==='timeline'" class="ops-card">
          <div class="ops-head"><h2>状态变化</h2>
            <select class="filter-select" aria-label="筛选时间线设备" v-model="deviceId" style="max-width:100%">
              <option :value="0">当前全部设备</option>
              <option :value="-1">历史设备及未绑定记录</option>
              <option v-for="d in report.devices" :key="d.id" :value="d.id">{{d.name}} · #{{d.id}}</option>
            </select>
          </div>
          <p>每 5 分钟采样，保留 31 天，显示最近 100 条变化。时间为采样时刻，间隔内的短暂变化可能未记录。选择设备可查看信号趋势。</p>
          <p v-if="deviceId===-1">旧版本未记录设备实例的采样和已移除或被替换的设备记录仅在这里显示。</p>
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
          <div v-for="d in history" class="ops-row" :key="d.id+'-'+d.ts+'-'+d.instance_id">
            <div><strong>{{d.archived ? (d.instance_id ? '历史设备' : '未绑定记录') : deviceNames.get(d.id)}} · #{{ d.id }}</strong><p>{{fmt(d.ts)}}</p></div>
            <div>{{d.change}} · {{d.online?'在线':'离线'}} · 信号 {{d.signal==null?'—':d.signal+'%'}}<p v-if="d.issues">{{d.issues}}</p></div>
          </div>
        </section>
        <section v-else class="ops-card">
          <div class="ops-head"><h2>当前告警</h2>
            <select class="filter-select" aria-label="告警类型" v-model="filter">
              <option value="all">全部</option><option value="offline">离线</option><option value="sim">SIM 异常</option>
            </select>
          </div>
          <p>超过 {{report.window}} 秒没有活动记录即标记离线。SIM 状态取最近上报，信号低于 20% 时提示。未插卡的备用卡槽也会列出。</p>
          <div class="ops-head">
            <p>登录后各页面均可提醒离线和恢复在线。开启浏览器通知后请保持网页打开，后台提醒可能受系统限制。</p>
            <button class="toolbar-btn" :disabled="prompting" @click="toggleNotify">{{notify?'关闭':'开启'}}浏览器通知</button>
          </div>
          <p v-if="notifyHelp" role="status">{{notifyHelp}}</p>
          <p v-if="hiddenIgnoredCount" class="ignored-toggle">
            <label><input type="checkbox" v-model="showIgnored" /> 显示已忽略的空卡槽告警（{{ hiddenIgnoredCount }}）</label>
          </p>
          <p v-if="!visibleAlerts.length">没有符合条件的告警</p>
          <div class="ops-row" v-for="a in visibleAlerts.slice((page-1)*15,page*15)" :key="a.id + '-' + a.issues.join(',')">
            <div><strong>{{a.name}} · #{{a.id}}</strong><p>最近活动 {{fmt(a.last)}}</p></div>
            <span>{{a.issues.join(' / ')}}</span>
            <button v-if="emptySlotOnly(a.issues) && isIgnored(ignoredSlots, a)" class="toolbar-btn" @click="restoreEmptySlot(a)">恢复告警</button>
            <button v-else-if="emptySlotOnly(a.issues)" class="toolbar-btn" @click="ignoreEmptySlot(a)">忽略空卡槽</button>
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
.trend{display:flex;gap:4px}.trend .ops-track{flex:1;max-width:44px;height:96px;margin:10px 0}
.backup-hub{display:flex;flex-direction:column;gap:18px;scroll-margin-top:12px}
.backup-hub>section{scroll-margin-top:12px}

.ops-tabs { display:grid; grid-template-columns:repeat(5,minmax(0,1fr)); gap:8px; margin-bottom:18px; }
.ops-tab {
  min-width:0; min-height:44px; padding:8px; display:flex; align-items:center; justify-content:center; gap:6px;
  border:1px solid var(--border-light); border-radius:var(--radius-md); background:var(--bg-card);
  color:var(--text-secondary); font-size:14px; line-height:1.4; font-weight:600; text-decoration:none;
}
.ops-tab svg { flex:none; }
.ops-tab-label { overflow-wrap:anywhere; text-align:center; }
.ops-tab:hover { border-color:var(--primary); color:var(--text-primary); }
.ops-tab.active { border-color:var(--primary); background:var(--primary-glow); color:var(--text-primary); box-shadow:var(--shadow-sm); }
.ops-tab:focus-visible { outline:2px solid var(--primary); outline-offset:2px; }
.ops-tab-badge {
  flex:none; min-width:18px; padding:0 4px; border-radius:999px; background:var(--warning-glow);
  color:var(--text-primary); border:1px solid var(--warning); text-align:center; font-size:11px; line-height:16px;
  font-variant-numeric:tabular-nums;
}
@media(max-width:1024px) { .ops-tabs { grid-template-columns:repeat(3,minmax(0,1fr)); } }
@media(max-width:560px) { .ops-tabs { grid-template-columns:repeat(2,minmax(0,1fr)); } .ops-tab { font-size:13px; } }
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
.ignored-toggle{margin-top:10px;font-size:13px;color:var(--text-secondary)}
.ignored-toggle label{display:flex;align-items:center;gap:6px;cursor:pointer}
@media(max-width:760px){.ops-grid{grid-template-columns:repeat(2,minmax(0,1fr));gap:9px}.ops-grid>*,.ops-card{padding:12px}.ops-bars{gap:2px;font-size:11px}.ops-grid span{font-size:12px}}
</style>
