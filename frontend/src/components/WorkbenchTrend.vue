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
            <stop stop-color="currentColor" stop-opacity=".24"/><stop offset="1" stop-color="currentColor" stop-opacity=".01"/>
          </linearGradient></defs>
          <path v-for="n in [4,3,2,1,0]" :key="n" :d="'M0 '+y(ceiling*n/4)+' H500'" stroke="var(--border)"/>
          <polygon :points="'8,163 '+line('incoming')+' '+x(rows.length-1)+',163'" fill="url(#workbench-fill)"/>
          <polyline v-for="key in keys" :key="key" :points="line(key)" :class="key"
            fill="none" stroke-width="2.5" stroke-linejoin="round" vector-effect="non-scaling-stroke"/>
        </svg>
        <div class="pick">
          <button v-for="(row,i) in rows" :key="row.ts" type="button" :aria-pressed="current.ts===row.ts"
            :aria-label="row.detail+' 收件 '+row.incoming+' 发件 '+row.outgoing"
            @focus="selected=row.ts" @click="selected=row.ts" @pointerenter="selected=row.ts">
            <span v-if="!hourMode || i%6===0 || i===rows.length-1" :style="{left:x(i)/5+'%'}">{{ row.label }}</span>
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
h2{font-size:16px}select{background:var(--bg-input);border:1px solid var(--border);border-radius:8px;color:inherit;font:inherit;font-size:13px;padding:6px}
.legend,.readout,.scale,.pick span{color:var(--text-secondary);font-size:12px;font-variant-numeric:tabular-nums}
.legend{justify-content:start;gap:22px;margin-top:12px}.legend span::before{content:"";display:inline-block;width:8px;height:8px;border-radius:50%;background:var(--primary);margin-right:6px}
.legend span+span::before{background:#7496ec}.legend b{margin-left:4px;color:var(--text-primary);font-size:15px}
.plot{display:flex;gap:8px;margin:10px 8px 27px 0}
.scale{display:flex;flex-direction:column;align-items:end;justify-content:space-between;line-height:16px}
.canvas{position:relative;min-width:0;flex:1;height:172px;color:var(--primary)}
svg{width:100%;height:100%}.incoming{stroke:var(--primary)}.outgoing{stroke:#7496ec;stroke-dasharray:6 3}
.pick{display:flex;position:absolute;inset:0}
.pick button{flex:1;min-width:0;padding:0;background:none;border:0;cursor:pointer}
.pick button[aria-pressed=true]{background:var(--primary-glow);opacity:.65}
.pick span{position:absolute;top:100%;transform:translateX(-50%);white-space:nowrap;font-size:11px}
.readout small{font-size:11px;margin-left:auto}
</style>
