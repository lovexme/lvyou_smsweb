<script setup>
import { computed, ref, watch } from 'vue'
import { useRoute } from 'vue-router'

const route = useRoute()
const tools = { alerts:'设备告警', tasks:'批量任务', backups:'配置备份', database:'数据库备份', timeline:'设备时间线' }
const selected = computed(() => {
  if (route.path === '/events' && route.query.tab === 'calls') return 'calls'
  if (route.path === '/operations' && Object.hasOwn(tools, route.query.tab)) return route.query.tab
  return ''
})
const expanded = ref(false)
watch(selected, tab => { if (tab) expanded.value = true }, { immediate: true })

const links = [
  ['/operations', '工作台', 'M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z'],
  ['/dashboard', '设备', 'M4 3h16v7H4z M4 14h16v7H4z M7 6h2 M7 17h2'],
  ['/numbers', '号码', 'M5 3h9l5 5v13H5z M9 12h6v5H9z'],
  ['/inbox', '收件箱', 'M3 5h18v14H3z M3 5l9 8 9-8'],
  ['/events', '事件中心', 'M2 12h5l3-8 4 16 3-8h5'],
  ['/push-setup', '推送接入', 'M3 18Q4 8 15 9V4l7 8-7 7v-5Q8 13 3 18Z'],
  ['/settings', '设置', 'M3 8h5m4 0h9M3 16h10m4 0h4M8 5h4v6H8zM13 13h4v6h-4z']
]
</script>
<template>
  <nav class="workspace-nav" aria-label="现代导航">
    <strong class="brand">
      <svg width="37" height="37" fill="none" viewBox="0 0 24 24" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" aria-hidden="true">
        <path d="M3 5h18v14H3z M3 5l9 8 9-8"/>
      </svg>
      绿邮 <small>6.0</small>
    </strong>
    <router-link v-for="[path,label,icon] in links" :key="path" :to="path" :aria-label="label" :title="label"
      :active-class="selected ? 'parent-link' : 'router-link-active'"
      :aria-current-value="selected ? 'false' : 'page'">
      <svg width="19" height="19" fill="none" viewBox="0 0 24 24" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true"><path :d="icon"/></svg>
      <span>{{ label }}</span>
    </router-link>
    <div class="side-links">
      <button type="button" :aria-expanded="expanded" aria-controls="more-links" @click="expanded=!expanded">
        更多功能
        <svg width="16" height="16" fill="none" viewBox="0 0 24 24" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg>
      </button>
      <div id="more-links" v-show="expanded">
        <router-link to="/events?tab=calls" :class="{current:selected==='calls'}"
          :aria-current-value="selected==='calls' ? 'page' : 'false'">通话中心</router-link>
        <router-link v-for="(label,tab) in tools" :key="tab" :to="{path:'/operations',query:{tab}}"
          :class="{current:selected===tab}" :aria-current-value="selected===tab ? 'page' : 'false'">{{ label }}</router-link>
      </div>
    </div>
  </nav>
</template>

<style scoped>
@media (min-width:1101px) {
  .workspace-nav { gap:8px; padding:27px 15px }
  .workspace-nav .brand { display:flex; align-items:center; gap:10px; padding:0 10px; margin-bottom:clamp(12px,5vh,40px); font-size:20px; letter-spacing:1px }
  .brand svg { padding:8px; background:#4ee1ab; color:#113c33; border-radius:12px }
  .brand small { font-size:14px; color:#d5ebe5; letter-spacing:0 }
  .workspace-nav > a, .side-links button { padding:12px 17px; gap:14px; font:500 14px/1.6 system-ui,sans-serif; color:#b6cfca; border-radius:10px }
  .workspace-nav > a svg { width:21px; height:21px }
  .side-links button { display:flex; width:100%; align-items:center; justify-content:space-between; background:none; border:0; cursor:pointer }
  .side-links button:hover { color:#75efc3; background:#235248 }
  .side-links button[aria-expanded=true] svg { transform:rotate(180deg) }
  .side-links a { padding:9px 12px 9px 30px }
}
@media (max-width:1100px) {
  .workspace-nav > a.parent-link { color:#74f1c3; background:#235248 }
}
</style>
