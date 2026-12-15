<script setup>
import { computed,ref,watch } from 'vue'
import { trendRows } from '../utils/workbench'

const props=defineProps({ report:{type:Object,required:true}, hourly:Boolean })
const emit=defineEmits(['change'])
const hourMode=computed(()=>props.hourly && !!props.report.hours?.length)
const rows=computed(()=>trendRows(props.report,hourMode.value))
const keys=['incoming','outgoing']
const totals=computed(()=>keys.map(key=>rows.value.reduce((sum,row)=>sum+row[key],0)))
const ceiling=computed(()=>Math.ceil(Math.max(1,...rows.value.flatMap(r=>[r.incoming,r.outgoing]))/4)*4)
const x=i=>8+484*i/Math.max(1,rows.value.length-1)
const y=n=>163-155*n/ceiling.value
const line=key=>rows.value.map((r,i)=>x(i)+','+y(r[key])).join(' ')
// Split pointer targets halfway between samples, including the chart edges.
function target(i) {
  const left=i===0 ? 0 : (x(i-1)+x(i))/10
  const right=i===rows.value.length-1 ? 100 : (x(i)+x(i+1))/10
  return {left:left+'%',width:(right-left)+'%','--point':(x(i)/5-left)*100/(right-left)+'%'}
}
const selected=ref(null)
watch(hourMode,()=>{selected.value=null})
const index=computed(()=>Math.max(0,rows.value.findIndex(p=>p.ts===selected.value)))
const current=computed(()=>selected.value===null || rows.value[index.value]?.ts!==selected.value
  ? rows.value.at(-1) : rows.value[index.value])
</script>

<template>
  <div class="heading">
    <h2>短信收发趋势</h2>
    <select aria-label="趋势时段" :value="hourMode?'hour':'day'" @change="emit('change',$event.target.value==='hour')">
      <option value="day">近 7 天</option>
      <option v-if="report.hours?.length" value="hour">近 24 小时</option>
    </select>
  </div>
  <div class="legend"><span>收件 <b>{{ totals[0] }}</b></span><span>发件 <b>{{ totals[1] }}</b></span></div>
  <template v-if="current">
    <div class="plot">
      <div class="scale"><span v-for="n in [4,3,2,1,0]" :key="n">{{ ceiling*n/4 }}</span></div>
      <div class="canvas">
        <svg viewBox="0 0 500 172" preserveAspectRatio="none" aria-hidden="true">
          <defs><linearGradient id="workbench-fill" x2="0" y2="1">
            <stop stop-color="#12b886" stop-opacity=".24"/><stop offset="1" stop-color="#12b886" stop-opacity=".01"/>
          </linearGradient></defs>
          <path v-for="n in [4,3,2,1,0]" :key="n" :d="'M0 '+y(ceiling*n/4)+' H500'" stroke="var(--border)"/>
          <polygon :points="'8,163 '+line('incoming')+' '+x(rows.length-1)+',163'" fill="url(#workbench-fill)"/>
          <polyline v-for="key in keys" :key="key" :points="line(key)" :class="key"
            fill="none" stroke-width="3.2" stroke-linecap="round" stroke-linejoin="round" vector-effect="non-scaling-stroke"/>
        </svg>
        <div class="pick">
          <button v-for="(row,i) in rows" :key="row.ts" type="button" :style="target(i)" :aria-pressed="current.ts===row.ts"
            :aria-label="row.detail+' 收件 '+row.incoming+' 发件 '+row.outgoing"
            @focus="selected=row.ts" @click="selected=row.ts" @pointerenter="selected=row.ts">
            <i v-for="key in keys" :key="key" aria-hidden="true" :class="key" :style="{top:y(row[key])/1.72+'%'}"/>
            <span v-if="!hourMode || i%6===0 || i===rows.length-1" :class="{minor:!hourMode && i%2===1}">{{ row.label }}</span>
          </button>
        </div>
      </div>
    </div>
    <div class="readout">{{ current.detail }} · 收件 {{ current.incoming }} · 发件 {{ current.outgoing }} <small>UTC+8</small></div>
  </template>
  <p v-else>暂无统计记录</p>
</template>

<style scoped>
.heading,.legend,.readout{display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap}
h2{font-size:16px}select{background:var(--bg-card);border:0;border-radius:6px;color:var(--primary);font:inherit;font-size:13px;padding:6px;cursor:pointer}
.legend,.readout,.scale,.pick span{color:var(--text-secondary);font-size:12px;font-variant-numeric:tabular-nums}
.legend{justify-content:start;gap:22px;margin-top:12px}.legend span::before{content:"";display:inline-block;width:8px;height:8px;border-radius:50%;background:#10ad82;margin-right:6px}
.legend span+span::before{background:#7496ec}.legend b{margin-left:4px;color:var(--text-primary);font-size:15px}
.plot{display:flex;gap:8px;margin:16px 10px 28px 0}
.scale{display:flex;flex-direction:column;align-items:end;justify-content:space-between;line-height:16px}
.canvas{position:relative;min-width:0;flex:1;height:clamp(140px,31cqi,195px);container-type:inline-size}
svg{width:100%;height:100%;display:block}
.incoming{stroke:#10ad82;background:#10ad82}
.outgoing{stroke:#7496ec;background:#7496ec}
.pick{position:absolute;inset:0}
.pick button{position:absolute;top:0;height:100%;min-width:0;padding:0;background:none;border:0;cursor:pointer}
.pick i,.pick span{position:absolute;left:var(--point);pointer-events:none}
.pick i{width:8px;height:8px;border-radius:50%;transform:translate(-50%,-50%)}
.pick button:hover i,.pick button:focus-visible i{box-shadow:0 0 0 2px var(--bg-card),0 0 0 4px var(--primary-glow)}
.pick span{top:calc(100% + 3px);transform:translateX(-50%);white-space:nowrap}
.pick button[aria-pressed=true] span{color:var(--primary);font-weight:600}
.readout{line-height:1.5}
.readout small{font-size:11px;margin-left:auto}
@container(max-width:290px){
  .pick .minor{display:none}
  .pick i{width:6px;height:6px}
  .pick span{font-size:11px}
}
</style>
