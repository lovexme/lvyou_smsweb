<script setup>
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
    <strong>绿邮 <small>控制台</small></strong>
    <router-link v-for="[path,label,icon] in links"  :key="path" :to="path" :aria-label="label" :title="label">
      <svg width="19" height="19" fill="none" viewBox="0 0 24 24" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true"><path :d="icon"/></svg>
      <span>{{ label }}</span>
    </router-link>
    <div class="side-links">
      <router-link to="/events?tab=calls" :class="{current:$route.path==='/events' && $route.query.tab==='calls'}">通话中心</router-link>
      <router-link v-for="(label,tab) in {alerts:'设备告警',tasks:'批量任务',backups:'配置备份',database:'数据库备份',timeline:'设备时间线'}"
        :key="tab" :to="{path:'/operations',query:{tab}}"
        :class="{current:$route.path==='/operations' && $route.query.tab===tab}">{{ label }}</router-link>
    </div>
  </nav>
</template>
