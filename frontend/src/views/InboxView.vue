<template>
  <div class="page-shell">
    <AppHeader
      :loading="loading"
      :unread-total="unreadCount"
      provides-unread
      :is-dark="isDark"
      :show-scan="false"
      @refresh="reload(page)"
      @logout="handleLogout"
      @toggle-theme="toggleTheme"
      @open-settings="$router.push('/settings')"
    />

    <div class="tab-bar" role="tablist" aria-label="短信记录" @keydown="moveTab">
      <button
        :class="['tab-btn', { active: tab === 'inbox' }]"
        role="tab" :tabindex="tab === 'inbox' ? 0 : -1"
        :aria-selected="tab === 'inbox'"
        @click="switchTab('inbox')"
      >
        收件箱
        <span v-if="unreadCount > 0" class="unread-badge">{{ unreadCount > 99 ? '99+' : unreadCount }}</span>
      </button>
      <button
        :class="['tab-btn', { active: tab === 'sent' }]"
        role="tab" :tabindex="tab === 'sent' ? 0 : -1"
        :aria-selected="tab === 'sent'"
        @click="switchTab('sent')"
      >
        发送记录
        <span v-if="unmatchedCount > 0" class="unmatched-badge" :title="`有 ${unmatchedCount} 条推送事件未关联到发送记录`">
          {{ unmatchedCount > 99 ? '99+' : unmatchedCount }}
        </span>
      </button>
    </div>

    <div class="toolbar">
      <div class="toolbar-left">
        <input
          v-model="keyword" aria-label="搜索短信记录"
          class="search-input"
          :placeholder="tab === 'inbox' ? '搜索号码/内容/设备...' : '搜索号码/内容/请求号...'"
          @keydown.enter="!$event.isComposing && reload(1)"
        />
        <select v-if="tab === 'sent'" v-model="statusFilter" aria-label="发送状态" class="filter-select" @change="reload(1)">
          <option value="">全部状态</option>
          <option v-for="(meta, key) in SENT_STATUS_META" :key="key" :value="key">{{ meta.label }}</option>
        </select>
        <label v-if="tab === 'inbox'" class="unread-toggle">
          <input v-model="unreadOnly" type="checkbox" @change="reload(1)" />
          只看未读
        </label>
      </div>
      <div class="toolbar-right">
        <button
          v-if="tab === 'inbox'"
          class="toolbar-btn"
          :disabled="!canMarkScope"
          @click="confirmRead()"
        >
          {{ keyword.trim() ? '匹配项已读' : '全部已读' }}{{ canMarkScope ? ' (' + readScope.unread + ')' : '' }}
        </button>
      </div>
    </div>

    <p class="retention-hint">
      {{ retentionDays > 0 ? '已读短信保留 ' + retentionDays + ' 天' : '已读短信不自动清理' }}
      <span v-if="tab === 'inbox' && unreadOnly"> · 展开后保留未读，读完可点「标为已读」</span>
      <span v-else-if="!error"> · 前台每 10 秒自动刷新</span>
      <span v-if="stale" role="status"> · 刷新失败，暂时显示上次结果</span>
    </p>

    <div v-if="tab === 'sent' && unmatchedCount > 0" class="unmatched-box" role="status">
      <strong>有 {{ unmatchedCount }} 条 502/503 推送事件未关联到发送记录</strong>
      <span>（可能由其它渠道发送、设备未登记，或发送记录已超过 24 小时关联窗）</span>
      <ul v-if="unmatchedEvents.length" class="unmatched-list">
        <li v-for="ev in unmatchedEvents" :key="ev.event_id">
          {{ ev.msg_type }} · {{ ev.peer || '号码未知' }} · 卡槽 {{ ev.slot || '-' }} ·
          {{ formatTs(ev.event_ts) }} · {{ ev.detail }}
        </li>
      </ul>
    </div>

    <div v-if="error" class="list-error" role="alert">
      <span>{{ error }}</span>
      <button type="button" class="toolbar-btn" :disabled="loading" @click="reload(retryPage ?? page)"><AppIcon name="refresh" :size="16" />{{ retryPage === null ? '刷新列表' : '重试' }}</button>
    </div>

    <div v-if="loading && items.length === 0" class="empty-state compact" role="status">
      <p>加载中…</p>
    </div>

    <div v-else-if="items.length === 0 && !error" class="empty-state compact" role="status">
      <p>{{ emptyText }}</p>
    </div>

    <ul v-else-if="items.length" class="msg-list">
      <li
        v-for="item in items"
        :key="item.id"
        :class="['msg-item', { unread: tab === 'inbox' && !item.is_read }]"
      >
        <button class="msg-main" :aria-expanded="expandedId === item.id" @click="toggleItem(item)">
          <span class="msg-head">
            <span v-if="tab === 'inbox' && !item.is_read" class="unread-dot" aria-label="未读"></span>
            <span class="msg-peer">{{ tab === 'inbox' ? item.peer || '未知号码' : item.phone }}</span>
            <span
              v-if="tab === 'sent'"
              :class="['status-pill', 'tone-' + sentStatusMeta(item.status).tone]"
            >{{ sentStatusMeta(item.status).label }}</span>
            <span class="msg-time">{{ formatTs(tab === 'inbox' ? item.received_ts : item.created_ts) }}</span>
          </span>
          <span :class="['msg-content', { expanded: expandedId === item.id }]">{{ item.content }}</span>
          <template v-if="tab === 'sent' && item.parts?.length">
            <span class="part-summary">{{ segmentLabel(item.parts) }}</span>
            <span v-if="expandedId === item.id" class="part-list">
              <span v-for="(part, index) in item.parts" :key="part.mr"
                :class="['status-pill', 'tone-' + segmentMeta(part).tone]">
                第 {{ index + 1 }} 段 · MR {{ part.mr }} · {{ segmentMeta(part).label }}{{ part.smsSt == null ? '' : ' (' + part.smsSt + ')' }}
              </span>
            </span>
          </template>
          <span class="msg-meta">
            <template v-if="item.instance_id">{{ item.current_instance ? '设备' : '历史设备' }} {{ item.devId || ('#' + item.device_id) }}</template>
            <template v-else>{{ item.devId ? '上报标识 ' + item.devId + ' · ' : '' }}设备未绑定</template>
            · 卡槽 {{ item.slot || '-' }}
            <template v-if="tab === 'sent' && item.detail"> · {{ item.detail }}</template>
            <template v-if="tab === 'sent' && item.updated_ts && item.updated_ts !== item.created_ts">
              · 更新 {{ formatTs(item.updated_ts) }}
            </template>
          </span>
        </button>
        <div v-if="tab === 'inbox'" class="msg-actions">
          <button
            v-if="otpOf(item)"
            type="button"
            class="toolbar-btn"
            :aria-label="'复制验证码 ' + otpOf(item)"
            :title="'复制验证码 ' + otpOf(item)"
            @click="copyOtp(item)"
          >验证码 {{ otpOf(item) }}</button>
          <button
            type="button"
            class="toolbar-btn"
            :disabled="!item.peer"
            :aria-label="'回复 ' + (item.peer || '')"
            :title="item.peer ? '用原接收卡回复该号码' : '没有可回复的号码'"
            @click="replyTo(item)"
          >回复</button>
          <button
            v-if="!item.is_read"
            class="toolbar-btn mark-read-btn" :disabled="marking || confirming"
            @click="updateRead(item)"
          >
            标为已读
          </button>
        </div>
        <div v-else class="msg-actions">
          <button
            type="button"
            class="toolbar-btn"
            :disabled="!item.phone"
            :aria-label="'再次编辑并发送 ' + (item.phone || '')"
            :title="item.phone ? '带原内容与原发送卡重新编辑' : '没有可用的发送记录'"
            @click="editSent(item)"
          >再次编辑</button>
        </div>
      </li>
    </ul>

    <Pagination
      :loading="loading"
      :page="page"
      :pages="pages"
      :page-size="pageSize"
      :total="total"
      @change="reload"
    />
  </div>
</template>

<script setup>
import { formatTs } from '../utils/localTime'
import AppIcon from '../components/AppIcon.vue'
// v1.2 B 路：收件箱 + 发送记录双页签。数据走自有 api/inbox.js。
// 无导出入口（禁批量导出）。
// v5.2.1 P1-15：接 AppHeader + page-shell，与其他页导航一致
// （非设备页同 PushSetup 隐藏扫描，刷新=重取当前页）。
// P1-14：列表/搜索/计数缓存注册会话清理，401/登出即清。
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { fetchVisiblePage, segmentMeta, segmentLabel, startVisiblePoll } from '../utils/inbox54'
import { useRouter } from 'vue-router'
import AppHeader from '../components/AppHeader.vue'
import Pagination from '../components/Pagination.vue'
import { useAuthStore, useNoticeStore } from '../stores'
import { useDialogStore } from '../stores/dialog'
import { useTheme } from '../composables/useTheme'
import { registerSessionReset } from '../utils/sessionReset'
import { copyText } from '../utils/clipboard'
import { extractOtp } from '../utils/otp'
import { openQuickSend } from '../utils/quickSend'
import {
  SENT_STATUS_META,
  errText,
  listInbox,
  listSent,
  markMatchingRead,
  markInboxRead,
  sentStatusMeta
} from '../api/inbox'

const dialog = useDialogStore()
const router = useRouter()
const authStore = useAuthStore()
const { isDark, toggleTheme } = useTheme()

const tab = ref('inbox')
const items = ref([])
const total = ref(0)
const page = ref(1)
const pageSize = ref(20)
const pages = ref(0)
const keyword = ref('')
const unreadOnly = ref(false)
const statusFilter = ref('')
const unreadCount = ref(null)
const unmatchedCount = ref(0)
const unmatchedEvents = ref([])
const retentionDays = ref(90)
const loading = ref(false)
const notice = useNoticeStore()
const retryPage = ref(null)
const error = ref('')
const expandedId = ref(null)
const stale = ref(false)
const marking = ref(false)
const confirming = ref(false)
const readScope = ref(null)
const canMarkScope = computed(() => tab.value === 'inbox' && !stale.value &&
  !loading.value && !marking.value && !confirming.value && readScope.value?.unread > 0 &&
  readScope.value.q === keyword.value.trim())
let session = 0
let stopPoll

const emptyText = computed(() => {
  if (tab.value === 'inbox' && unreadOnly.value && !keyword.value.trim()) return '没有未读短信'
  if (keyword.value.trim()) return '没有匹配的短信，换个关键词试试'
  return tab.value === 'inbox'
    ? '暂无收到的短信（需设备开启 501 推送并指向本服务）'
    : '暂无发送记录'
})

let unreadRevision = 0
let readQueue = Promise.resolve()
const queuedReads = new Set()
let loadSeq = 0
let inFlight = false
let hasLoaded = false
async function reload(targetPage = 1, quiet = false) {
  if (authStore.status === 'guest') return
  const seq = ++loadSeq
  const revision = unreadRevision
  const current = () => seq === loadSeq
  inFlight = true
  loading.value = !quiet
  if (!quiet) {
    if (searchTimer !== null) targetPage = 1
    clearTimeout(searchTimer)
    searchTimer = null
    retryPage.value = null
    error.value = ''
  }
  try {
    const inbox = tab.value === 'inbox'
    const params = { page: targetPage, page_size: pageSize.value, q: keyword.value.trim() }
    if (inbox) params.read_scope = 1
    if (inbox && unreadOnly.value) params.unread = 1
    if (!inbox && statusFilter.value) params.status = statusFilter.value
    const result = await fetchVisiblePage(inbox ? listInbox : listSent, params, current)
    if (!current() || !result) return
    const { data } = result
    items.value = data.items || []
    total.value = data.total || 0
    pages.value = data.pages || 0
    page.value = result.page
    if (inbox) {
      if (revision === unreadRevision) {
        unreadCount.value = data.unread_count
        readScope.value = data.read_scope
      }
      retentionDays.value = data.retention_days ?? retentionDays.value
    } else {
      unmatchedCount.value = data.unmatched_count || 0
      unmatchedEvents.value = data.unmatched_events || []
      listInbox({ page_size: 1 }).then(r => {
        if (current() && revision === unreadRevision) unreadCount.value = r.unread_count || 0
      }).catch(() => {})
    }
    if (!items.value.some(row => row.id === expandedId.value)) expandedId.value = null
    error.value = ''
    stale.value = false
    hasLoaded = true
  } catch (e) {
    if (!current()) return
    // Keep last valid data and counts on proxy/malformed response. Never
    // depict a failed request as an empty inbox or a successful mark-read.
    readScope.value = null
    stale.value = hasLoaded
    if (quiet && hasLoaded && !error.value) return
    retryPage.value = targetPage
    error.value = errText(e, tab.value === 'inbox' ? '收件箱加载失败，请刷新核对' : '发送记录加载失败，请刷新核对')
  } finally {
    if (current()) { loading.value = false; inFlight = false }
  }
}

function moveTab(event) {
  if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return
  event.preventDefault()
  const tabs = event.currentTarget.querySelectorAll('[role="tab"]')
  const next = event.key === 'Home' ? 0 : event.key === 'End' ? 1 : Number(tab.value === 'inbox')
  tabs[next].focus()
  tabs[next].click()
}

function switchTab(next) {
  if (tab.value === next) return
  items.value = []
  total.value = 0
  pages.value = 0
  page.value = 1
  hasLoaded = false
  stale.value = false
  expandedId.value = null
  readScope.value = null
  tab.value = next
  // 清空搜索词时跳过 watch 的防抖 reload，避免切 tab 双请求
  clearTimeout(searchTimer)
  suppressKeywordWatch = keyword.value !== ''
  keyword.value = ''
  reload(1)
}

let searchTimer = null
let suppressKeywordWatch = false
watch(keyword, () => {
  clearTimeout(searchTimer)
  searchTimer = null
  if (suppressKeywordWatch) {
    suppressKeywordWatch = false
    return
  }
  // 会话已失效时不再发请求（清理把 keyword 置空也会触发本 watch）
  if (authStore.status === 'guest') return
  searchTimer = setTimeout(() => reload(1), 400)
})

// v5.9.9：收件箱高频操作——识别并复制验证码；按原接收卡回复该号码。
function otpOf(item) {
  return extractOtp(item?.content)
}

async function copyOtp(item) {
  const code = otpOf(item)
  if (!code) return
  const ok = await copyText(code)
  notice.set(ok ? '已复制验证码 ' + code : '复制失败，请手动选择验证码', ok ? 'ok' : 'warn')
}

// 发送记录重新编辑：带入原收件人、原内容与原发送卡，确认后手动再发。
function editSent(item) {
  openQuickSend({
    mode: 'sms',
    toPhone: item.phone || '',
    content: item.content || '',
    replyCard: { deviceId: item.device_id, slot: item.slot, instanceId: item.instance_id || '' }
  })
}

function replyTo(item) {
  if (!item?.peer) return
  openQuickSend({
    mode: 'sms',
    toPhone: item.peer,
    replyCard: { deviceId: item.device_id, slot: item.slot, instanceId: item.instance_id || '' }
  })
}

async function handleLogout() {
  await authStore.logout(true)
  router.push('/login')
}

// P1-14：会话失效/登出清收件箱/发送记录缓存与搜索词；在途响应
// 以 loadSeq 作废，不得在重登后写回旧会话短信。
const _unregisterSessionReset = registerSessionReset(() => {
  stopPoll?.()
  session++
  loadSeq++
  unreadRevision++
  readQueue = Promise.resolve()
  queuedReads.clear()
  readScope.value = null
  confirming.value = false
  marking.value = false
  stale.value = false
  hasLoaded = false
  inFlight = false
  clearTimeout(searchTimer)
  tab.value = 'inbox'
  items.value = []
  total.value = 0
  page.value = 1
  pages.value = 0
  keyword.value = ''
  unreadOnly.value = false
  statusFilter.value = ''
  unreadCount.value = null
  unmatchedCount.value = 0
  unmatchedEvents.value = []
  retentionDays.value = 90
  loading.value = false
  error.value = ''
  expandedId.value = null
})
onUnmounted(() => {
  session++
  loadSeq++
  clearTimeout(searchTimer)
  stopPoll?.()
  _unregisterSessionReset()
})

async function confirmRead() {
  if (!canMarkScope.value) return
  const generation = session
  const scope = readScope.value
  const range = scope.q ? '匹配「' + scope.q + '」的' : '收件箱中的'
  const warning = scope.expired ? '其中 ' + scope.expired + ' 条已超过保留期，标记后可能被自动清理。' : ''
  confirming.value = true
  try {
    const confirmed = await dialog.confirm({
      title: '批量标记已读',
      message: '将' + range + scope.unread + ' 条未读短信标为已读（含其他页）。新收到的短信保留未读。' + warning,
      confirmText: '标记 ' + scope.unread + ' 条',
      danger: scope.expired > 0
    })
    if (!confirmed || generation !== session || tab.value !== 'inbox' ||
        scope.q !== keyword.value.trim() || stale.value) return
    const data = await markMatchingRead(scope)
    if (generation !== session) return
    unreadRevision++
    unreadCount.value = data.unread_count
    readScope.value = null
    notice.set('已标记 ' + data.updated + ' 条短信为已读', 'ok')
    await reload(1)
  } catch (e) {
    if (generation === session) {
      readScope.value = null
      stale.value = true
      retryPage.value = null
      error.value = errText(e, '批量标记结果未确认，请刷新核对')
    }
  } finally {
    if (generation === session) confirming.value = false
  }
}

function updateRead(item) {
  const id = item.id
  const generation = session
  if (confirming.value || queuedReads.has(id)) return readQueue
  queuedReads.add(id)
  marking.value = true
  readQueue = readQueue.then(async () => {
    if (generation !== session) return
    try {
      const data = await markInboxRead(id)
      if (generation !== session) return
      unreadRevision++
      // API validates explicit ok=true and authoritative count beforehand.
      unreadCount.value = data.unread_count
      if (tab.value === 'inbox') {
        for (const row of items.value) {
          if (row.id === id) row.is_read = true
        }
        const refreshScope = !!readScope.value
        readScope.value = null
        if (unreadOnly.value || inFlight || refreshScope) await reload(page.value)
      }
    } catch (e) {
      if (generation === session && tab.value === 'inbox') {
        retryPage.value = null
        error.value = errText(e, '标记已读失败')
      }
    } finally {
      if (generation === session) {
        queuedReads.delete(id)
        marking.value = queuedReads.size > 0
      }
    }
  })
  return readQueue
}

async function toggleItem(item) {
  expandedId.value = expandedId.value === item.id ? null : item.id
  if (tab.value === 'inbox' && !item.is_read && !unreadOnly.value) await updateRead(item)
}

onMounted(() => {
  reload(1)
  stopPoll = startVisiblePoll(() => {
    if (tab.value === 'inbox' && unreadOnly.value && expandedId.value !== null) return
    if (searchTimer === null && !error.value && !inFlight && !marking.value && !confirming.value) reload(page.value, true)
  }, 10000)
})
</script>

<style scoped>
.unread-badge, .unmatched-badge {
  display: inline-block; min-width: 18px; padding: 0 5px; margin-left: 6px;
  border-radius: 9px; font-size: 11px; line-height: 18px; text-align: center;
  background: var(--action-danger); color: var(--on-primary); vertical-align: 1px;
}
.unmatched-badge { background: var(--action-warning); }
.unread-toggle { display: inline-flex; align-items: center; gap: 6px; color: var(--text-muted); font-size: 14px; }
.retention-hint { color: var(--text-muted); font-size: 12px; margin: 0 0 12px; }
.unmatched-box {
  border: 1px solid var(--warning, #d97706); border-radius: var(--radius-md, 10px);
  padding: 12px 14px; margin-bottom: 14px; font-size: 13px;
  background: var(--bg-card); color: var(--text-primary);
}
.unmatched-list { margin: 8px 0 0; padding-left: 18px; color: var(--text-muted); }
.unmatched-list li { margin: 3px 0; word-break: break-all; }
.msg-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 10px; }
.msg-item {
  display: flex; align-items: flex-start; gap: 10px;
  background: var(--bg-card); border: 1px solid var(--border);
  border-radius: var(--radius-md, 10px); padding: 12px 14px;
}
.msg-item.unread { border-left: 3px solid var(--primary); }
.msg-main {
  flex: 1; min-width: 0; text-align: left; background: none; border: none;
  padding: 0; cursor: pointer; color: var(--text-primary); font: inherit;
  display: flex; flex-direction: column; gap: 5px;
}
.msg-head { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.unread-dot { width: 8px; height: 8px; border-radius: 50%; background: var(--primary); flex: none; }
.msg-peer { font-weight: 600; word-break: break-all; }
.msg-time { margin-left: auto; color: var(--text-muted); font-size: 12px; white-space: nowrap; }
.msg-content {
  color: var(--text-primary); font-size: 14px; line-height: 1.5;
  display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical;
  overflow: hidden; word-break: break-word; white-space: pre-wrap;
}
.msg-content.expanded { -webkit-line-clamp: unset; }
.msg-meta { color: var(--text-muted); font-size: 12px; word-break: break-all; }
.status-pill {
  font-size: 12px; padding: 1px 8px; border-radius: 999px;
  border: 1px solid var(--border); color: var(--text-muted); white-space: nowrap;
}
.status-pill.tone-ok { color: var(--success, #16a34a); border-color: var(--success, #16a34a); }
.status-pill.tone-err { color: var(--danger, #dc2626); border-color: var(--danger, #dc2626); }
.status-pill.tone-warn { color: var(--warning, #d97706); border-color: var(--warning, #d97706); }
.status-pill.tone-info { color: var(--primary); border-color: var(--primary); }
.msg-actions { flex: none; display: flex; flex-direction: column; align-items: stretch; gap: 6px; }
.mark-read-btn { flex: none; }
.part-list { display: flex; flex-wrap: wrap; gap: 6px; max-width: 100%; }
.part-summary { color: var(--text-muted); font-size: 13px; }
.part-list .status-pill { white-space: normal; overflow-wrap: anywhere; }
.msg-main > span { max-width: 100%; overflow-wrap: anywhere; }
.retention-hint span { color: var(--warning); }
@media (max-width: 640px) {
  .msg-time { margin-left: 0; width: 100%; }
  .mark-read-btn { min-height: 44px; padding: 6px 8px; font-size: 12px; }
  .msg-actions { flex-direction: row; flex-wrap: wrap; justify-content: flex-end; }
  .msg-item { flex-wrap: wrap; }
  .toolbar-left, .toolbar-right { width: 100%; }
  .search-input { flex: 1; min-width: 0; }
}
</style>
