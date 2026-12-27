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
      @refresh="reload()"
      @logout="handleLogout"
      @toggle-theme="toggleTheme"
      @open-settings="$router.push('/settings')"
    />

    <div class="tab-bar">
      <button
        :class="['tab-btn', { active: tab === 'events' }]"
        :aria-pressed="tab === 'events'" @click="switchTab('events')"
      >
        事件时间线
      </button>
      <button
        :class="['tab-btn', { active: tab === 'calls' }]"
        :aria-pressed="tab === 'calls'" @click="switchTab('calls')"
      >
        通话记录
      </button>
      <button class="tab-btn" @click="$router.push('/dashboard')">设备列表</button>
    </div>

    <div class="toolbar">
      <div class="toolbar-left ev-filters">
        <input
          v-model="q" aria-label="搜索事件或通话"
          class="search-input"
          :placeholder="tab === 'events' ? '搜索摘要/号码/设备ID...' : '搜索对方号码/设备ID...'"
          @keydown.enter="!$event.isComposing && !loading && applyFilters()"
        />
        <input
          v-model="deviceId" aria-label="设备数字 ID"
          class="search-input ev-device"
          inputmode="numeric"
          placeholder="设备数字ID（可选）"
          @keydown.enter="!$event.isComposing && !loading && applyFilters()"
        />
        <select v-if="tab === 'events'" v-model="typeFilter" aria-label="事件类型" class="filter-select">
          <option value="">全部类型</option>
          <option v-for="t in typeOptions" :key="t.value" :value="t.value">
            {{ t.value }} {{ t.label }}
          </option>
        </select>
        <template v-else>
          <select v-model="directionFilter" aria-label="通话方向" class="filter-select">
            <option value="">全部方向</option>
            <option value="incoming">来电</option>
            <option value="outgoing">去电</option>
          </select>
          <select v-model="stateFilter" aria-label="通话状态" class="filter-select">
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

    <p class="ev-hint">按本地时间筛选，包含结束分钟内的全部记录。</p>
    <p v-if="errorText" class="list-error" role="alert">
      {{ errorText }}
      <button type="button" class="toolbar-btn" :disabled="loading" @click="reload(retryPage)"><AppIcon name="refresh" :size="16" />重试</button>
    </p>
    <p v-if="loading && !items.length" class="empty-state compact" role="status">加载中…</p>
    <p v-else-if="!items.length && !errorText" class="empty-state compact" role="status">
      {{ tab === 'events' ? '暂无事件（设备推送到达后在此按时间倒序展示）' : '暂无通话记录' }}
    </p>

    <div v-else-if="tab === 'events'" class="ev-list">
      <div v-for="e in items" :key="e.id" class="ev-item">
        <span class="ev-time-text">{{ formatTs(e.event_ts || e.received_ts) }}</span>
        <span class="ev-badge">{{ e.msg_type }} {{ eventTypeLabel(e.msg_type) }}</span>
        <span class="ev-main">
          {{ e.summary || '-' }}
          <span v-if="e.peer" class="ev-sub">对方 {{ e.peer }}</span>
          <span v-if="e.slot" class="ev-sub">SIM{{ e.slot }}</span>
          <span v-if="e.sub_type != null" class="ev-sub">subType {{ e.sub_type }}</span>
          <span v-if="e.code != null" class="ev-sub">code {{ e.code }}</span>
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
      </div>
    </div>

    <Pagination
      :loading="loading"
      :page="page"
      :pages="pages"
      :page-size="pageSize"
      :total="total"
      @change="changePage"
    />
  </div>
</template>

<script setup>
import { localMinute, formatTs } from '../utils/localTime'
import AppIcon from '../components/AppIcon.vue'
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import { storeToRefs } from 'pinia'
import { useAuthStore, useNoticeStore, useScanStore } from '../stores'
import AppHeader from '../components/AppHeader.vue'
import Pagination from '../components/Pagination.vue'
import { useDeviceActions } from '../composables/useDeviceActions'
import { useTheme } from '../composables/useTheme'
import { validateTimelineFilters } from '../utils/responseContracts'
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
} from '../api/events'

const router = useRouter()
const authStore = useAuthStore()
const scanStore = useScanStore()
const { scanning } = storeToRefs(scanStore)
const { isDark, toggleTheme } = useTheme()
const { startScanAdd, cancelScanAdd } = useDeviceActions()

const tab = ref('events')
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

let loadSeq = 0
const retryPage = ref(1)
async function reload(targetPage = page.value) {
  const seq = ++loadSeq
  loading.value = true
  errorText.value = ''
  try {
    const common = {
      page: targetPage,
      pageSize: pageSize.value,
      deviceId: deviceId.value.trim(),
      from: localMinute(fromLocal.value),
      to: localMinute(toLocal.value, true),
      q: q.value
    }
    validateTimelineFilters(common)
    const data =
      tab.value === 'events'
        ? await fetchEvents({ ...common, type: typeFilter.value })
        : await fetchCalls({
            ...common,
            direction: directionFilter.value,
            state: stateFilter.value
          })
    if (seq !== loadSeq) return
    if (data.total > 0 && targetPage > data.pages) return await reload(data.pages)
    page.value = data.total > 0 ? data.page : 1
    items.value = data.items
    total.value = data.total
    pages.value = data.pages
  } catch (e) {
    if (seq !== loadSeq) return
    // 失败保留上一页列表并展示 detail，不清空冒充无记录
    retryPage.value = targetPage
    errorText.value = apiErrorText(e, '加载失败') + (items.value.length ? '，已保留上次结果' : '')
  } finally {
    if (seq === loadSeq) loading.value = false
  }
}

function switchTab(next) {
  if (tab.value === next) return
  // 切 tab 先清旧 tab 列表：同 tab 刷新失败保留旧列表，但旧数据不得
  // 按新 tab 模板渲染冒充新 tab 内容（请求失败时错位列表会永久保留）。
  items.value = []
  total.value = 0
  pages.value = 0
  errorText.value = ''
  tab.value = next
  page.value = 1
  reload()
}

function applyFilters() {
  reload(1)
}

function resetFilters() {
  q.value = ''
  deviceId.value = ''
  typeFilter.value = ''
  directionFilter.value = ''
  stateFilter.value = ''
  fromLocal.value = ''
  toLocal.value = ''
  reload(1)
}

function changePage(next) {
  reload(next)
}

async function handleLogout() {
  await authStore.logout(true)
  router.push('/login')
}

// P1-14：会话失效/登出清事件/通话缓存与筛选；在途响应作废。
const _unregisterSessionReset = registerSessionReset(() => {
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
  if (document.hidden || errorText.value || page.value !== 1 || loading.value || authStore.status !== 'authed') return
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
    void scanStore.restore()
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
.ev-filters {
  flex-wrap: wrap;
  gap: 8px;
}
.ev-device {
  max-width: 170px;
}
.ev-hint { font-size: 13px; color: var(--text-muted); }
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
.ev-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin: 12px 0;
}
.ev-item {
  overflow-wrap: anywhere;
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
.ev-sub {
  color: var(--text-secondary);
  margin-left: 8px;
  font-size: 13px;
}
.ev-device-text {
  color: var(--text-secondary);
  max-width: 100%;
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
</style>
