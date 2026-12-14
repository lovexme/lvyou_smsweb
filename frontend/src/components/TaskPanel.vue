<script setup>
import { computed, onUnmounted, ref, shallowRef } from 'vue'
import { taskHistory } from '../stores/tasks.js'

const tasks = shallowRef([])
const now = ref(Date.now())
let timer
const unsubscribe = taskHistory.subscribe(next => {
  tasks.value = next
  clearInterval(timer)
  now.value = Date.now()
  if (next.some(t => !t.done)) timer = setInterval(() => { now.value = Date.now() }, 1000)
})
onUnmounted(() => { unsubscribe(); clearInterval(timer) })
const active = computed(() => tasks.value.filter(t => !t.done).length)
const names = { running: '等待结果', success: '成功', failed: '失败', unknown: '未确认', accepted: '已受理，待确认', latest: '已是最新' }
const duration = t => Math.max(0, Math.floor(((t.end || now.value) - t.start) / 1000))
</script>

<template>
  <section class="tasks" aria-label="批量任务中心">
    <div class="task-heading">
      <h3>批量任务 <small v-if="active" aria-live="polite">{{ active }} 项进行中</small></h3>
      <button class="toolbar-btn" :disabled="tasks.length === active" @click="taskHistory.clearFinished()">清空已结束</button>
    </div>
    <p>仅记录本标签页发起的批量写入，保留最近 30 项已结束任务。刷新或退出后清空。结果以请求返回时为准，未确认时请先核对设备。</p>
    <div v-if="!tasks.length" class="task-empty">还没有批量任务</div>
    <details v-for="t in tasks" :key="t.key">
      <summary>
        <strong>{{ t.label }} · {{ t.devices.length }} 台</strong>
        <span>{{ new Date(t.start).toLocaleTimeString('zh-CN') }} · {{ duration(t) }} 秒</span>
        <div v-if="t.done" class="counts">
          <span class="success">成功 {{ t.counts.success }}</span>
          <span :class="{ failed: t.counts.failed }">失败 {{ t.counts.failed }}</span>
          <span :class="{ unknown: t.counts.unknown }">未确认 {{ t.counts.unknown }}</span>
          <span v-if="t.counts.latest">已是最新 {{ t.counts.latest }}</span>
        </div>
        <div v-else class="running">进行中，等待服务器返回逐台结果</div>
      </summary>
      <ul>
        <li v-for="d in t.devices" :key="d.id">设备 #{{ d.id }} <span :class="d.status">{{ names[d.status] }}</span></li>
      </ul>
    </details>
  </section>
</template>

<style scoped>
.tasks {padding:clamp(14px,3vw,22px);background:var(--bg-card);border:1px solid var(--border);border-radius:var(--radius-lg);color:var(--text-primary);min-width:0}
.task-heading,.counts {display:flex;align-items:center;flex-wrap:wrap;gap:10px}
.task-heading {justify-content:space-between}
h3 {font-size:17px}
p,summary,ul,.task-empty {font-size:13px;line-height:1.7;color:var(--text-secondary)}
p {margin:10px 0}
.task-empty {text-align:center;padding:22px}
details {border-top:1px solid var(--border)}
summary {cursor:pointer;padding:12px 0}
strong {color:var(--text-primary);margin-right:12px}
ul {display:grid;grid-template-columns:repeat(auto-fit,minmax(min(180px,100%),1fr));gap:5px;padding:0 0 14px;list-style:none}
.success {color:var(--success)}
.failed {color:var(--danger)}
.unknown,.accepted {color:var(--warning)}
.running,small {color:var(--primary)}
</style>
