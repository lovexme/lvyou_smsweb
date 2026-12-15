<template>
  <div class="page-shell">
    <AppHeader
      :loading="loading"
      :scanning="scanning"
      :cancelling="scanStore.cancelling"
      :scan-status="scanStore.scanStatus"
      :is-dark="isDark"
      @scan="startScanAdd"
      @cancel-scan="cancelScanAdd"
      @refresh="reload"
      @logout="handleLogout"
      @toggle-theme="toggleTheme"
      @open-settings="$router.push('/settings')"
    />

    <div class="tab-bar">
      <button
        :class="['tab-btn', { active: tab === 'events' }]"
        @click="switchTab('events')"
      >
        事件时间线
      </button>
      <button
        :class="['tab-btn', { active: tab === 'calls' }]"
        @click="switchTab('calls')"
      >
        通话记录
      </button>
      <button class="tab-btn" @click="$router.push('/dashboard')">设备列表</button>
    </div>

    <div v-if="tab === 'calls'" class="call-tools">
      <div role="group" aria-label="快速筛选通话" class="call-filters">
        <button v-for="filter in callFilters" :key="filter.label" class="toolbar-btn"
          :aria-pressed="directionFilter === filter.direction && stateFilter === filter.state"
          @click="filterCalls(filter)">{{ filter.label }}</button>
      </div>
      <button class="toolbar-btn new-dial" :disabled="dialBusy" @click="prepareDial()">新建拨号</button>
      <p>回拨只带入对方号码，进入拨号页后请手动选择 SIM 卡并确认拨出。</p>
    </div>

    <div class="toolbar">
      <div class="toolbar-left ev-filters" :class="{ 'for-calls': tab === 'calls' }">
        <input
          v-model="q"
          class="search-input"
          :placeholder="tab === 'events' ? '搜索摘要/号码/设备ID...' : '搜索对方号码/设备ID...'"
          @keyup.enter="applyFilters"
        />
        <input
          v-model="deviceId"
          class="search-input ev-device"
          inputmode="numeric"
          placeholder="设备数字ID（可选）"
          @keyup.enter="applyFilters"
        />
        <select v-if="tab === 'events'" v-model="typeFilter" class="filter-select">
          <option value="">全部类型</option>
          <option v-for="t in typeOptions" :key="t.value" :value="t.value">
            {{ t.value }} {{ t.label }}
          </option>
        </select>
        <template v-else>
          <select v-model="directionFilter" class="filter-select">
            <option value="">全部方向</option>
            <option value="incoming">来电</option>
            <option value="outgoing">去电</option>
          </select>
          <select v-model="stateFilter" class="filter-select">
            <option value="">全部状态</option>
            <option value="dialing">拨号中</option>
            <option value="ringing">振铃中</option>
            <option value="answered">通话中</option>
            <option value="ended">已结束</option>
            <option value="failed">失败</option>
          </select>
        </template>
        <label class="ev-time">
          从
          <input v-model="fromLocal" type="datetime-local" class="form-input ev-dt" />
        </label>
        <label class="ev-time">
          到
          <input v-model="toLocal" type="datetime-local" class="form-input ev-dt" />
        </label>
        <button class="toolbar-btn" :disabled="loading" @click="applyFilters">查询</button>
        <button class="toolbar-btn" :disabled="loading" @click="resetFilters">重置</button>
      </div>
    </div>

    <p v-if="errorText" class="ev-error" role="alert">
      {{ errorText }}
      <button class="toolbar-btn" @click="reload">重试</button>
    </p>
    <p v-else-if="loading" class="ev-empty" role="status">加载中...</p>
    <p v-else-if="!items.length" class="ev-empty">
      {{ tab === 'events' ? '暂无事件（设备推送到达后在此按时间倒序展示）' : '暂无通话记录' }}
    </p>

    <div v-else-if="tab === 'events'" class="ev-list">
      <div v-for="e in items" :key="e.id" class="ev-item">
        <span class="ev-time-text">{{ formatTs(e.event_ts || e.received_ts) }}</span>
        <span class="ev-badge">{{ e.msg_type }} {{ eventTypeLabel(e.msg_type) }}</span>
        <span class="ev-main">
          <template v-if="e.sim_issue">
            <strong>{{ e.sim_issue.title }}</strong>
            <span v-if="e.sim_issue.note != null" class="ev-sub">note={{ e.sim_issue.note }}</span>
          </template>
          <template v-else>{{ e.summary || '-' }}</template>
          <span v-if="e.peer" class="ev-sub">对方 {{ e.peer }}</span>
          <span v-if="e.slot" class="ev-sub">SIM{{ e.slot }}</span>
          <span v-if="e.sub_type != null" class="ev-sub">subType {{ e.sub_type }}</span>
          <span v-if="e.code != null" class="ev-sub">code {{ e.code }}</span>
          <span v-if="e.sim_issue" class="ev-issue-hint">{{ e.sim_issue.hint }}</span>
        </span>
        <span class="ev-device-text">
          {{ e.devId || (e.device_id ? '#' + e.device_id : '未知设备') }}
        </span>
        <span v-if="e.parse_status && e.parse_status !== 'ok'" class="ev-parse">
          {{ e.parse_status }}
        </span>
      </div>
    </div>

    <div v-else class="ev-list">
      <div v-for="c in items" :key="c.id" class="ev-item">
        <span class="ev-time-text">{{ formatTs(c.started_ts) }}</span>
        <span class="ev-badge">{{ directionLabel(c.direction) }}</span>
        <span class="ev-main">
          {{ c.peer || '未知号码' }}
          <span v-if="c.slot" class="ev-sub">SIM{{ c.slot }}</span>
          <span class="ev-sub">时长 {{ durationLabel(c) }}</span>
          <span v-if="c.answered_ts" class="ev-sub">接通 {{ formatTs(c.answered_ts) }}</span>
          <span v-if="c.ended_ts" class="ev-sub">结束 {{ formatTs(c.ended_ts) }}</span>
        </span>
        <span class="ev-device-text">
          {{ c.devId || (c.device_id ? '#' + c.device_id : '未知设备') }}
        </span>
        <span :class="['ev-state', `ev-state-${c.state}`]">
          {{ callStateLabel(c.state) }}
        </span>
        <button v-if="callbackNumber(c)" class="toolbar-btn callback" :disabled="dialBusy"
          :aria-label="'回拨 ' + callbackNumber(c) + '，打开拨号页'"
          @click="prepareDial(c)">回拨</button>
      </div>
    </div>

    <Pagination
      :page="page"
      :pages="pages"
      :page-size="pageSize"
      :total="total"
      @change="changePage"
    />
  </div>
</template>

<script setup>
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { storeToRefs } from 'pinia'
import { useMessaging } from '../composables/useMessaging'
import { callbackNumber, callFilters, eventTab } from '../utils/callCenter'
import { useAuthStore, useDialogStore, useNoticeStore, useScanStore } from '../stores'
import AppHeader from '../components/AppHeader.vue'
import Pagination from '../components/Pagination.vue'
import { useDeviceActions } from '../composables/useDeviceActions'
import { useTheme } from '../composables/useTheme'
import { registerSessionReset } from '../utils/sessionReset'
import {
  fetchEvents,
  fetchCalls,
  apiErrorText,
  EVENT_TYPE_LABELS,
  eventTypeLabel,
  callStateLabel,
  directionLabel,
  durationLabel,
  formatTs
} from '../api/events'

const router = useRouter()
const authStore = useAuthStore()
const scanStore = useScanStore()
const { scanning } = storeToRefs(scanStore)
const { isDark, toggleTheme } = useTheme()
const { startScanAdd, cancelScanAdd } = useDeviceActions()

const route = useRoute()
const dialog = useDialogStore()
const notices = useNoticeStore()
const {
  dialSender, dialPhone, ttsText, dialing, hangingUp, sending,
  dialStatusText, hangupStatusText, hangupTarget
} = useMessaging()
const preparing = ref(false)
const dialBusy = computed(() => preparing.value || sending.value || dialing.value || hangingUp.value)
let session = 0
const tab = ref(eventTab(route.query.tab))
const items = ref([])
const total = ref(0)
const page = ref(1)
const pageSize = ref(50)
const pages = ref(0)
const loading = ref(false)
const errorText = ref('')

const q = ref('')
const deviceId = ref('')
const typeFilter = ref('')
const directionFilter = ref('')
const stateFilter = ref('')
const fromLocal = ref('')
const toLocal = ref('')

const typeOptions = computed(() =>
  Object.entries(EVENT_TYPE_LABELS).map(([value, label]) => ({ value, label }))
)

function toEpoch(local) {
  if (!local) return ''
  const ms = new Date(local).getTime()
  return Number.isNaN(ms) ? '' : Math.floor(ms / 1000)
}

let loadSeq = 0
async function reload() {
  const seq = ++loadSeq
  loading.value = true
  errorText.value = ''
  try {
    const common = {
      page: page.value,
      pageSize: pageSize.value,
      deviceId: deviceId.value.trim(),
      from: toEpoch(fromLocal.value),
      to: toEpoch(toLocal.value),
      q: q.value
    }
    const data =
      tab.value === 'events'
        ? await fetchEvents({ ...common, type: typeFilter.value })
        : await fetchCalls({
            ...common,
            direction: directionFilter.value,
            state: stateFilter.value
          })
    if (seq !== loadSeq) return
    items.value = data.items
    total.value = data.total
    pages.value = data.pages
    // 末页删空/过滤收缩时夹紧页码重取（与设备列表同纪律）
    if (data.total > 0 && page.value > data.pages) {
      page.value = data.pages
      await reload()
    }
  } catch (e) {
    if (seq !== loadSeq) return
    items.value = []
    total.value = 0
    pages.value = 0
    errorText.value = apiErrorText(e, '加载失败')
  } finally {
    if (seq === loadSeq) loading.value = false
  }
}

function switchTab(next) {
  if (tab.value === next) return
  const query = { ...route.query }
  if (next === 'calls') query.tab = 'calls'
  else delete query.tab
  router.push({ path: '/events', query })
}

watch(() => route.query.tab, value => {
  if (route.path !== '/events' || tab.value === eventTab(value)) return
  tab.value = eventTab(value)
  items.value = []
  resetFilters()
})

function filterCalls({ direction, state }) {
  directionFilter.value = direction
  stateFilter.value = state
  applyFilters()
}

async function prepareDial(record = null) {
  if (dialBusy.value || authStore.status !== 'authed') return
  const phone = record ? callbackNumber(record) : ''
  if (record && !phone) return
  const generation = session
  preparing.value = true
  try {
    if (dialSender.value || dialPhone.value || ttsText.value) {
      const accepted = await dialog.confirm({
        title: '替换当前拨号草稿？',
        message: '将清除原号码、已选卡和 TTS 内容。若仍在通话，请先返回设备页挂机。',
        confirmText: '替换并编辑',
        cancelText: '保留草稿'
      })
      if (!accepted) return
    }
    if (generation !== session || tab.value !== 'calls' || authStore.status !== 'authed' ||
        sending.value || dialing.value || hangingUp.value) return
    const failure = await router.push({ path: '/dashboard', query: { compose: 'dial' } })
    if (failure || generation !== session || authStore.status !== 'authed' ||
        router.currentRoute.value.path !== '/dashboard') return
    dialSender.value = ''
    dialStatusText.value = ''
    hangupStatusText.value = ''
    hangupTarget.value = null
    ttsText.value = ''
    dialPhone.value = phone
  } catch {
    if (generation === session) notices.set('无法打开拨号页，请重试', 'err')
  } finally {
    preparing.value = false
  }
}

function applyFilters() {
  page.value = 1
  reload()
}

function resetFilters() {
  q.value = ''
  deviceId.value = ''
  typeFilter.value = ''
  directionFilter.value = ''
  stateFilter.value = ''
  fromLocal.value = ''
  toLocal.value = ''
  page.value = 1
  reload()
}

function changePage(next) {
  page.value = next
  reload()
}

async function handleLogout() {
  await authStore.logout(true)
  router.push('/login')
}

// P1-14：会话失效/登出清事件/通话缓存与筛选；在途响应作废。
const _unregisterSessionReset = registerSessionReset(() => {
  session++
  loadSeq++
  tab.value = 'events'
  items.value = []
  total.value = 0
  page.value = 1
  pages.value = 0
  loading.value = false
  errorText.value = ''
  q.value = ''
  deviceId.value = ''
  typeFilter.value = ''
  directionFilter.value = ''
  stateFilter.value = ''
  fromLocal.value = ''
  toLocal.value = ''
})
// 仅在时间线首页、窗口可见且筛选框没有正在编辑时刷新。
function followLatest() {
  if (document.hidden || page.value !== 1 || loading.value || authStore.status !== 'authed') return
  if (document.activeElement?.matches('input,select,textarea') || document.querySelector('.modal-overlay')) return
  reload()
}
const followTimer = setInterval(followLatest, 15000)
document.addEventListener('visibilitychange', followLatest)
onUnmounted(() => {
  loadSeq++
  clearInterval(followTimer)
  document.removeEventListener('visibilitychange',followLatest)
  _unregisterSessionReset()
})

onMounted(async () => {
  const ok = await authStore.restore()
  if (ok) {
    await reload()
  } else if (authStore.status === 'guest') {
    router.push('/login')
  } else {
    useNoticeStore().set('无法确认登录状态（网络异常），请检查服务后刷新', 'warn')
    await reload()
  }
})
</script>

<style scoped>
.call-tools, .call-filters {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}
.call-tools { margin: 12px 0; }
.call-tools p { margin: 0; width: 100%; color: var(--text-secondary); font-size: 13px; }
.call-tools .new-dial { margin-left: auto; }
.call-filters button[aria-pressed="true"], .new-dial {
  color: var(--on-primary);
  background: var(--primary);
  border-color: var(--primary);
}
@media (max-width: 600px) {
  .call-tools button, .callback { min-height: 40px; padding: 8px 11px; }
  .ev-item .ev-main { min-width: 0; flex: 1 0 100%; }
  .ev-item .ev-device-text { white-space: normal; overflow-wrap: anywhere; }
  .ev-filters .ev-time, .ev-filters .ev-dt { min-width: 0; max-width: 100%; }
  .ev-filters .ev-dt { flex: 1; }
  .callback { margin-left: auto; }
}

.ev-filters {
  flex-wrap: wrap;
  gap: 8px;
}
.ev-device {
  max-width: 170px;
}
.ev-time {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 13px;
}
.ev-dt {
  width: auto;
  padding: 6px 8px;
}
.ev-error {
  color: var(--danger, #ef4444);
  margin: 16px 0;
}
.ev-empty {
  opacity: 0.7;
  margin: 32px 0;
  text-align: center;
}
.ev-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin: 12px 0;
}
.ev-item {
  display: flex;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
  padding: 10px 12px;
  border: 1px solid var(--border, rgba(128, 128, 128, 0.3));
  border-radius: 8px;
}
.ev-time-text {
  font-variant-numeric: tabular-nums;
  opacity: 0.8;
  white-space: nowrap;
}
.ev-badge {
  font-weight: 600;
  white-space: nowrap;
}
.ev-main {
  flex: 1;
  min-width: 200px;
  word-break: break-all;
}
.ev-issue-hint {
  display: block;
  margin-top: 4px;
  color: var(--text-secondary);
  font-size: 13px;
  line-height: 1.6;
}
.ev-sub {
  opacity: 0.7;
  margin-left: 8px;
  font-size: 13px;
}
.ev-device-text {
  opacity: 0.8;
  white-space: nowrap;
}
.ev-parse {
  color: var(--warning, #f59e0b);
  font-size: 13px;
}
.ev-state {
  font-weight: 600;
  white-space: nowrap;
}
.ev-state-answered,
.ev-state-ringing,
.ev-state-dialing {
  color: var(--warning, #f59e0b);
}
.ev-state-failed {
  color: var(--danger, #ef4444);
}

.modern .ev-filters {
  display:grid; grid-template-columns:repeat(4,minmax(0,1fr)); align-items:center;
  padding:14px; background:var(--bg-card); border:1px solid var(--border); border-radius:15px
}
.modern .ev-filters :is(input,select,button) { width:100%; max-width:none; min-width:0; height:42px }
.modern .ev-device { background-image:none; padding-left:12px }
.modern .ev-filters:not(.for-calls) .search-input:first-child { grid-column:span 2 }
.modern .ev-time { min-width:0; white-space:nowrap; color:var(--text-secondary) }
.modern .ev-time .ev-dt { flex:1; background:var(--bg-input); font-size:13px }
.modern .ev-filters button:first-of-type,.modern .new-dial { color:white; background:#007959; border-color:transparent }
.modern .ev-filters button:first-of-type:hover:enabled,.modern .new-dial:hover:enabled { background:#00634b }
.modern .ev-list { gap:10px }
.modern .ev-item { padding:16px; border-radius:15px; background:var(--bg-card); font-size:14px }
.modern .ev-device-text,.modern .ev-time-text { color:var(--text-secondary); font-size:12px; opacity:1; white-space:normal; overflow-wrap:anywhere }
.modern .ev-badge,.modern .callback { color:var(--primary); background:var(--primary-glow); padding:5px 9px; border-radius:8px; font-size:13px }
.modern .callback { min-height:40px; padding-inline:17px; border-color:transparent }
.modern .callback:hover { border-color:var(--primary) }
.modern .ev-main { line-height:1.65 }
@media(min-width:1061px) {
  .modern .ev-filters { grid-template-columns:repeat(8,minmax(0,1fr)) }
  .modern .ev-filters .search-input:first-child { grid-column:span 4 }
  .modern .ev-device,.modern .ev-filters:not(.for-calls) select { grid-column:span 2 }
  .modern .ev-time { grid-column:span 3 }
}
@media(max-width:1060px) {
  .modern .ev-filters { grid-template-columns:repeat(2,minmax(0,1fr)); padding:12px }
  .modern .ev-filters .search-input:first-child { grid-column:span 2 }
  .modern .ev-filters.for-calls .ev-device { grid-column:span 2 }
}
@media(max-width:780px) {
  .modern .tab-bar { display:flex; margin-bottom:12px }
  .modern .tab-btn { flex:1; padding:6px 2px; font-size:13px; min-height:40px }
  .modern .call-filters { display:grid; grid-template-columns:repeat(5,minmax(0,1fr)); gap:5px; width:100% }
  .modern .call-filters button { padding:6px 0; min-height:40px }
  .modern .new-dial { width:100%; min-height:42px }
  .modern .call-tools p { font-size:12px; line-height:1.6 }
  .modern .ev-time { grid-column:span 2 }
  .modern .ev-filters select { padding-inline:7px }
  .modern .ev-item { padding:14px; gap:9px }
  .modern .ev-time-text { order:-1; margin-left:auto }
  .modern .ev-badge { order:-2 }
  .modern .ev-item .ev-main { flex:1 0 100%; min-width:0 }
}
</style>
