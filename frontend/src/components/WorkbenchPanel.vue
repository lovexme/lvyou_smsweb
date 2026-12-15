<script setup>
import { computed, onUnmounted, ref, watch } from 'vue'
import { recentPath, unreadPath } from '../utils/inboxLinks.js'
import { listInbox } from '../api/inbox'
import { modules, preferences, shortcuts } from '../utils/workbench'
import { registerSessionReset } from '../utils/sessionReset'
import DeskIcon from './DeskIcon.vue'
import WorkbenchTrend from './WorkbenchTrend.vue'

const props=defineProps({report:{type:Object,required:true},unread:Number,editing:Boolean})
const key='lvyou.workbench.v1'
const storageNotice=ref('')
const pref=ref(preferences())
try { pref.value=preferences(localStorage.getItem(key)) }
catch { storageNotice.value='当前浏览器不允许保存偏好。' }
watch(pref,value=>{
  try {localStorage.setItem(key,JSON.stringify(value));storageNotice.value=''}
  catch {storageNotice.value='无法保存到浏览器，本页暂时使用当前设置。'}
},{deep:true})

const visible=computed(()=>pref.value.order.filter(id=>!pref.value.hidden.includes(id)))
function move(i,delta) {
  const list=pref.value.order
  const [item]=list.splice(i,1)
  list.splice(i+delta,0,item)
}
const counters=computed(()=>[
  ['在线设备',props.report.online,'/dashboard'],
  ['SIM 卡',props.report.sim_count ?? '—','/numbers'],
  ['未读短信',props.unread ?? '—',unreadPath],
  ['离线设备',props.report.total-props.report.online,'/operations?tab=alerts&filter=offline']
])
const warnings=computed(()=>[...props.report.warnings].sort((a,b)=>Number(a.online)-Number(b.online)).slice(0,4))
const recent=ref(null), inboxError=ref(false), reveal=ref(false)
let seq=0
function clear(){seq++;recent.value=null;inboxError.value=false;reveal.value=false}
const unregister=registerSessionReset(clear)
onUnmounted(()=>{clear();unregister()})
async function loadRecent() {
  if (!visible.value.includes('recent')) {clear();return}
  const ticket=++seq
  try {
    const data=await listInbox({page:1,page_size:4})
    if (ticket!==seq)return
    if (!Array.isArray(data.items))throw Error()
    recent.value=data.items.slice(0,4)
    inboxError.value=false
  } catch {if(ticket===seq)inboxError.value=true}
}
watch([()=>props.report,()=>visible.value.includes('recent')],loadRecent,{immediate:true})
function time(ts) {
  return ts ? new Date(ts*1000).toLocaleString('zh-CN',{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',hour12:false}) : '暂无记录'
}
</script>

<template>
  <div class="workbench">
    <p v-if="storageNotice" role="status">{{storageNotice}}</p>
    <section class="card editor" v-if="editing">
      <div>
        <div class="row"><h2>工作台模块</h2><button @click="pref=preferences()">恢复默认</button></div>
        <p>至少保留一项。调整会自动保存到本浏览器。</p>
        <div class="module" v-for="(id,i) in pref.order" :key="id">
          <span>{{ modules[id] }}</span>
          <button :disabled="!i" :aria-label="modules[id]+'上移'" @click="move(i,-1)">↑</button>
          <button :disabled="i===pref.order.length-1" :aria-label="modules[id]+'下移'" @click="move(i,1)">↓</button>
          <button :disabled="visible.length===1 && visible.includes(id)" :aria-label="modules[id]+(visible.includes(id)?'隐藏':'显示')"
            @click="pref.hidden=visible.includes(id)?[...pref.hidden,id]:pref.hidden.filter(k=>k!==id)">
            {{visible.includes(id)?'隐藏':'显示'}}
          </button>
        </div>
      </div>
      <div>
        <h2>快捷操作 · {{pref.quick.length}}/4</h2>
        <p>按点选顺序排列，选满后可先取消一项。</p>
        <div class="options">
          <button v-for="([name],id) in shortcuts" :key="id" :aria-pressed="pref.quick.includes(id)"
            :disabled="pref.quick.includes(id)?pref.quick.length===1:pref.quick.length>=4"
            @click="pref.quick=pref.quick.includes(id)?pref.quick.filter(k=>k!==id):[...pref.quick,id]">
            {{pref.quick.includes(id)?pref.quick.indexOf(id)+1+' · ':''}}{{name}}
          </button>
        </div>
      </div>
    </section>
    <nav class="actions" aria-label="快捷操作">
      <router-link v-for="id in pref.quick" :key="id" :to="shortcuts[id][1]">
        <DeskIcon class="tile" :name="id"/>{{shortcuts[id][0]}}
        <span aria-hidden="true">↗</span>
      </router-link>
    </nav>
    <div class="counters">
      <router-link v-for="([label,n,path],index) in counters" class="card" :key="label" :to="path">
        <div><span>{{label}}</span><strong>{{n}}</strong></div>
        <DeskIcon :name="['devices','numbers','sms','offline'][index]"/>
      </router-link>
    </div>
    <div class="modules">
      <article v-for="id in visible" :key="id" :class="['card',id]">
        <WorkbenchTrend v-if="id==='trend'" :report="report" :hourly="pref.hourly" @change="pref.hourly=$event"/>
        <template v-if="id==='alerts'">
          <div class="row">
            <h2>需要关注 · {{report.warnings.length}}</h2>
            <router-link to="/operations?tab=alerts">全部告警 →</router-link>
          </div>
          <p v-if="!warnings.length">{{report.total?'暂无设备告警':'暂未添加设备'}}</p>
          <router-link v-for="item in warnings" :key="item.id" :to="{path:'/dashboard',query:{deviceId:item.id}}" class="entry">
            <DeskIcon class="tile" name="devices"/>
            <div><strong>{{item.name || '设备 #'+item.id}}</strong><p>{{item.issues.join(' / ')}}</p></div>
            <span :class="{offline:!item.online}">{{item.online?'异常':'离线'}}</span>
          </router-link>
        </template>
        <template v-if="id==='recent'">
          <div class="row">
            <h2>最近消息</h2>
            <button v-if="recent?.length" :aria-pressed="reveal" @click="reveal=!reveal">{{reveal?'隐藏正文':'显示正文'}}</button>
            <router-link to="/inbox">全部消息 →</router-link>
          </div>
          <p v-if="inboxError" role="status">收件箱刷新失败{{recent?'，保留上次结果':''}}。<button @click="loadRecent">重试</button></p>
          <p v-else-if="!recent">正在读取消息…</p>
          <p v-else-if="!recent.length">暂无收件记录</p>
          <router-link v-for="msg in recent" :key="msg.id" :to="recentPath(msg.id)" class="entry">
            <DeskIcon class="tile" name="sms"/>
            <div><strong><i v-if="!msg.is_read" aria-label="未读"/>{{msg.peer || '未知号码'}}</strong>
              <p>{{reveal ? msg.content : (msg.devId || '设备 '+(msg.device_id ?? '—'))+' · SIM '+(msg.slot ?? '—')}}</p>
            </div>
            <time>{{time(msg.received_ts)}}</time>
          </router-link>
        </template>
      </article>
    </div>
  </div>
</template>

<style scoped>
.workbench{container-type:inline-size;display:grid;grid-template-columns:minmax(0,1fr);gap:18px;margin-bottom:18px}
h2{font-size:16px;line-height:1.8;margin-right:auto}
a,button{color:var(--primary);text-decoration:none;font-size:13px;font-family:inherit;font-weight:550}
button{cursor:pointer;border:1px solid var(--border);padding:7px 10px;background:var(--bg-card);border-radius:8px}
button:disabled{cursor:default;opacity:.48}
button[aria-pressed=true],button:enabled:hover,.actions a:hover,.entry:hover,.counters a:hover{background:var(--primary-glow)}
.row,.entry,.module,.options{display:flex;align-items:center;gap:8px}
.row,.entry{justify-content:space-between}.row,.options{flex-wrap:wrap}
.actions,.counters,.modules,.editor{display:grid;gap:16px}
.actions,.counters{grid-template-columns:repeat(4,minmax(0,1fr))}
.actions a{display:flex;align-items:center;gap:12px;font-size:15px;color:var(--text-primary);padding:14px;background:var(--bg-card);border:1px solid var(--border);border-radius:16px}
.actions span{margin-left:auto;color:var(--text-muted)}
.tile{box-sizing:content-box;padding:10px;flex:none;background:var(--primary-glow);color:var(--primary);border-radius:12px}
.actions a:nth-child(2) .tile{background:#e7eeff;color:#416ce7}
.actions a:nth-child(3) .tile{background:#ffebd5;color:#bd5700}
.actions a:nth-child(4) .tile{background:#efe9ff;color:#8054de}
:global(:root:not(.light-theme) .workbench .actions a:nth-child(2) .tile){background:#263754;color:#a1bcff}
:global(:root:not(.light-theme) .workbench .actions a:nth-child(3) .tile){background:#453325;color:#ffb76e}
:global(:root:not(.light-theme) .workbench .actions a:nth-child(4) .tile){background:#362d50;color:#c3aaff}
.card{color:var(--text-primary);padding:20px;min-width:0;background:var(--bg-card);border:1px solid var(--border);border-radius:16px}
.counters span,p,time{color:var(--text-secondary);font-size:13px;font-weight:400}
.counters strong{display:block;font-size:31px;margin-top:5px;line-height:1.25;font-variant-numeric:tabular-nums}
.counters a{display:flex;align-items:center;justify-content:space-between;gap:4px;overflow-wrap:anywhere}
.counters svg{width:32px;height:32px;flex:none;color:var(--primary);stroke-width:1.4}
.counters a:first-child{background:#007d5b;color:white;border-color:transparent}
.counters a:first-child:hover{background:#00684c}
.counters a:first-child span{color:white}
.counters a:first-child svg{color:#89efcc}
.counters a:nth-child(3) svg{color:#658bff}
.counters a:last-child svg{color:#ff8b3d}
.modules,.editor{grid-template-columns:minmax(0,1.8fr) minmax(0,1fr)}
.modules article:last-child:nth-child(odd){grid-column:1/-1}
.entry{padding:16px 0;gap:12px}
.entry+.entry{border-top:1px solid var(--border)}
.entry:last-child{padding-bottom:0}
.entry>div{min-width:0;flex:1}.entry p,.entry strong{display:block;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}
.entry strong{color:var(--text-primary);font-size:14px}.entry span,.entry time{flex:none}
.entry span{color:var(--warning);background:color-mix(in srgb,var(--warning) 12%,transparent);border-radius:6px;padding:4px 9px;font-size:12px}
.entry i{background:var(--primary);display:inline-block;height:7px;width:7px;border-radius:50%;margin-right:7px}
p{margin-top:10px;line-height:1.6}.entry p{margin-top:3px}
.module,.options{margin-top:10px}.module span{margin-right:auto;font-size:14px}
@container (max-width:900px){
  .actions a{gap:7px;padding:10px;font-size:14px}
  .actions span{display:none}
  .counters a{padding:14px}
  .counters svg{width:24px;height:24px}
}
@container (max-width:800px){.modules,.editor{grid-template-columns:minmax(0,1fr)}}
@container (max-width:650px){
  .tile{padding:7px;border-radius:9px}
  .modules{gap:12px}

  .actions,.counters{grid-template-columns:repeat(2,minmax(0,1fr));gap:8px}
  .card{padding:12px}.counters strong{font-size:22px}
  .counters a{padding:11px 14px}.entry .tile{margin-right:4px}
  .counters strong{margin-top:0}time{font-size:11px}.entry{gap:5px}
}
</style>
