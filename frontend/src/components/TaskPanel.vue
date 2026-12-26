<script setup>
import { computed, onMounted, onUnmounted, ref, shallowRef } from 'vue'
import { taskHistory, savedTask } from '../stores/tasks.js'
import { api } from '../api/client.js'
import { registerSessionReset } from '../utils/sessionReset.js'

const action = ref('')
const tasks = shallowRef([])
const now = ref(Date.now())
const busy = ref(false), error = ref(''), loaded = ref(false)
let timer, stopped = false, lastLoad = 0, local = []
const unsubscribe = taskHistory.subscribe(next => { local = next })
function stop() {
  stopped = true
  clearInterval(timer)
  tasks.value = []
  local = []
  unsubscribe()
}
const unregister = registerSessionReset(stop)
async function load(clear = false, manual = false) {
  if (stopped || busy.value) return
  const ids = tasks.value.filter(t => t.done).map(t => t.key)
  if (clear && !window.confirm('清空当前账号的已结束任务？进行中的操作不受影响。')) return
  action.value = clear ? 'clear' : manual ? 'refresh' : ''
  busy.value = true
  try {
    if (clear) {
      await api.post('/api/jobs/clear', { ids })
      if (stopped) return
      taskHistory.clearFinished()
    }
    const {data} = await api.get('/api/jobs')
    if (stopped) return
    tasks.value = data.items.map(savedTask)
    loaded.value = true
    error.value = ''
  } catch {
    if (stopped) return
    if (!loaded.value) tasks.value = local
    error.value = loaded.value ? '同步失败，显示上次读取的任务。' : '无法读取服务器记录，暂时仅显示本页操作。'
  } finally {
    action.value = ''
    busy.value = false
    lastLoad = Date.now()
  }
}
onMounted(() => {
  load()
  timer = setInterval(() => {
    now.value = Date.now()
    if (!document.hidden && now.value - lastLoad >= (active.value ? 3000 : 15000)) load()
  }, 1000)
})
onUnmounted(() => { stop(); unregister() })
const rollback = { ok: '已回滚', conflict: '回滚冲突，请核查', failed: '回滚失败，请核查' }
const active = computed(() => tasks.value.filter(t => !t.done).length)
const names = { running: '等待结果', success: '成功', failed: '失败', unknown: '未确认', accepted: '已受理，待确认', latest: '已是最新' }
const duration = t => Math.max(0, Math.floor(((t.end || now.value) - t.start) / 1000))
</script>

<template>
  <section class="tasks" aria-label="批量任务中心">
    <div class="task-heading">
      <h3>批量任务 <small v-if="active" aria-live="polite">{{ active }} 项进行中</small></h3>
      <div class="counts">
        <button class="toolbar-btn" :disabled="busy" @click="load(false, true)">{{ action === 'refresh' ? '刷新中…' : '刷新任务' }}</button>
        <button class="toolbar-btn danger" :disabled="busy || !loaded || tasks.length === active" @click="load(true)">{{ action === 'clear' ? '清空中…' : '清空已结束' }}</button>
      </div>
    </div>
    <p>服务器按账号保留最近 30 项已结束任务。任务中断不会自动重试，未确认时请先核对设备。</p>
    <p v-if="error" class="failed" role="alert">{{ error }}</p>
    <div v-else-if="busy && !loaded" role="status">加载中…</div>
    <div v-else-if="!tasks.length && loaded" role="status" class="task-empty">还没有批量任务</div>
    <details v-for="t in tasks" :key="t.key">
      <summary>
        <strong>{{ t.label }} · {{ t.devices.length }} 台</strong>
        <span>{{ new Date(t.start).toLocaleString('zh-CN') }} · {{ t.end === 0 ? '记录中断' : duration(t) + ' 秒' }}</span>
        <div v-if="t.done" class="counts">
          <span class="success">成功 {{ t.counts.success }}</span>
          <span :class="{ failed: t.counts.failed }">失败 {{ t.counts.failed }}</span>
          <span :class="{ unknown: t.counts.unknown }">未确认 {{ t.counts.unknown }}</span>
          <span v-if="t.counts.latest">已是最新 {{ t.counts.latest }}</span>
        </div>
        <div v-else class="running">进行中，等待服务器返回逐台结果</div>
      </summary>
      <ul>
        <li v-for="d in t.devices" :key="d.id">设备 #{{ d.id }} <span :class="d.status">{{ names[d.status] }}</span>
          <span v-if="rollback[d.rollback]" :class="d.rollback === 'ok' ? 'success' : 'failed'"> · {{ rollback[d.rollback] }}</span>
          <span v-if="d.snapshot_id"> · 快照 #{{ d.snapshot_id }}</span>
        </li>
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
