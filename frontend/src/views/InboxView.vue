<template>
  <div class="page-shell">
    <AppHeader
      :loading="loading"
      :unread-total="unreadCount"
      :is-dark="isDark"
      :show-scan="false"
      @refresh="reload(page)"
      @logout="handleLogout"
      @toggle-theme="toggleTheme"
      @open-settings="$router.push('/settings')"
    />

    <div class="tab-bar" role="tablist">
      <button
        :class="['tab-btn', { active: tab === 'inbox' }]"
        role="tab"
        :aria-selected="tab === 'inbox'"
        @click="switchTab('inbox')"
      >
        收件箱
        <span v-if="unreadCount > 0" class="unread-badge">{{ unreadCount > 99 ? '99+' : unreadCount }}</span>
      </button>
      <button
        :class="['tab-btn', { active: tab === 'sent' }]"
        role="tab"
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
          v-model="keyword"
          class="search-input"
          :placeholder="tab === 'inbox' ? '搜索号码/内容/设备...' : '搜索号码/内容/请求号...'"
          @keyup.enter="reload(1)"
        />
        <select v-if="tab === 'sent'" v-model="statusFilter" class="filter-select" @change="reload(1)">
          <option value="">全部状态</option>
          <option v-for="(meta, key) in SENT_STATUS_META" :key="key" :value="key">{{ meta.label }}</option>
        </select>
        <label v-if="tab === 'inbox'" class="unread-toggle">
          <input v-model="unreadOnly" type="checkbox" @change="reload(1)" />
          只看未读
        </label>
      </div>
      <div class="toolbar-right">
        <button class="toolbar-btn compose-btn" :disabled="composing" @click="composeSms()">发短信</button>
        <button
          v-if="tab === 'inbox'"
          class="toolbar-btn"
          :disabled="loading || marking || unreadCount === 0"
          @click="updateRead(null)"
        >
          全部已读
        </button>
        <button class="toolbar-btn local-refresh" :disabled="loading" @click="reload(page)">刷新</button>
      </div>
    </div>

    <p class="retention-hint">
      {{ retentionDays > 0 ? '已读短信保留 ' + retentionDays + ' 天' : '已读短信不自动清理' }} · 前台每 10 秒自动刷新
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

    <div v-if="error" class="inbox-error" role="alert">
      <span>{{ error }}</span>
      <button class="toolbar-btn" @click="reload(page)">重试</button>
    </div>

    <div v-else-if="loading && items.length === 0" class="empty-state">
      <p>加载中…</p>
    </div>

    <div v-else-if="items.length === 0" class="empty-state">
      <p>{{ emptyText }}</p>
    </div>

    <ul v-else ref="msgList" class="msg-list">
      <li
        v-for="item in items"
        :key="item.id"
        :data-message-id="item.id"
        :class="['msg-item', { unread: tab === 'inbox' && !item.is_read }]"
      >
        <button class="msg-main" :aria-expanded="expandedId === item.id" @click="toggleItem(item)">
          <span class="msg-head">
            <span v-if="tab === 'inbox' && !item.is_read" class="unread-dot" aria-label="未读"></span>
            <span class="msg-peer">{{ tab === 'inbox' ? item.peer || '未知号码' : item.phone }}</span>
            <span
              v-if="tab === 'sent'"
              :class="['status-pill', 'tone-' + sentStatusMeta(item.status).tone]"
            >{{ item.status === 'sent' && item.parts?.length > 1 ? '已提交运营商' : sentStatusMeta(item.status).label }}</span>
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
            设备 {{ item.devId || item.device_id || '-' }} · 卡槽 {{ item.slot || '-' }}
            <template v-if="tab === 'sent' && item.detail"> · {{ item.detail }}</template>
            <template v-if="tab === 'sent' && item.updated_ts && item.updated_ts !== item.created_ts">
              · 更新 {{ formatTs(item.updated_ts) }}
            </template>
          </span>
        </button>
        <div class="msg-actions">
          <button
            v-if="makeReplyDraft(tab, item)"
            class="toolbar-btn reply-btn"
            :disabled="composing || sending"
            :title="tab === 'inbox' ? '前往短信编辑，核对原卡槽后再发送' : '复制到编辑框，手动确认后再发送'"
            @click="composeSms(item)"
          >{{ tab === 'inbox' ? '回复' : '再编辑' }}</button>
          <span v-else class="msg-meta">号码不可用</span>
          <button
            v-if="tab === 'inbox' && !item.is_read"
            class="toolbar-btn" :disabled="marking"
            @click="updateRead(item)"
          >
            标为已读
          </button>
        </div>
      </li>
    </ul>

    <Pagination
      :page="page"
      :pages="pages"
      :page-size="pageSize"
      :total="total"
      @change="reload"
    />
  </div>
</template>

<script setup>
// v1.2 B 路：收件箱 + 发送记录双页签。数据走自有 api/inbox.js。
// 无导出入口（禁批量导出）。
// v5.2.1 P1-15：接 AppHeader + page-shell，与其他页导航一致
// （非设备页同 PushSetup 隐藏扫描，刷新=重取当前页）。
// P1-14：列表/搜索/计数缓存注册会话清理，401/登出即清。
import { inboxTarget } from '../utils/inboxLinks.js'
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { fetchVisiblePage, segmentMeta, segmentLabel, startVisiblePoll } from '../utils/inbox54'
import { useRouter } from 'vue-router'
import AppHeader from '../components/AppHeader.vue'
import Pagination from '../components/Pagination.vue'
import { useAuthStore, useDialogStore, useNoticeStore } from '../stores'
import { useMessaging } from '../composables/useMessaging'
import { makeReplyDraft, stageReplyDraft } from '../utils/replyDraft.js'
import { useTheme } from '../composables/useTheme'
import { registerSessionReset } from '../utils/sessionReset'
import {
  SENT_STATUS_META,
  errText,
  listInbox,
  listSent,
  markAllInboxRead,
  markInboxRead,
  sentStatusMeta
} from '../api/inbox'

const router = useRouter()
const authStore = useAuthStore()
const dialog = useDialogStore()
const notices = useNoticeStore()
const { sending, toPhone, content, smsPending } = useMessaging()
const composing = ref(false)
const { isDark, toggleTheme } = useTheme()

const tab = ref('inbox')
const items = ref([])
const total = ref(0)
const page = ref(1)
const pageSize = ref(20)
const pages = ref(0)
const keyword = ref('')
const initialTarget = inboxTarget(router.currentRoute.value.query)
const unreadOnly = ref(initialTarget.unread)
const msgList = ref(null)
let requestedId = initialTarget.messageId
const statusFilter = ref('')
const unreadCount = ref(0)
const unmatchedCount = ref(0)
const unmatchedEvents = ref([])
const retentionDays = ref(90)
const loading = ref(false)
const error = ref('')
const expandedId = ref(null)
const stale = ref(false)
const marking = ref(false)
let session = 0
let stopPoll

const emptyText = computed(() => {
  if (tab.value === 'inbox' && unreadOnly.value && !keyword.value.trim()) return '没有未读短信'
  if (keyword.value.trim()) return '没有匹配的短信，换个关键词试试'
  return tab.value === 'inbox'
    ? '暂无收到的短信（需设备开启 501 推送并指向本服务）'
    : '暂无发送记录'
})

function formatTs(ts) {
  if (!ts) return '-'
  const d = new Date(ts * 1000)
  const pad = (n) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
}

let loadSeq = 0
let inFlight = false
async function reload(targetPage = 1, quiet = false) {
  if (authStore.status === 'guest') return
  const seq = ++loadSeq
  const current = () => seq === loadSeq
  inFlight = true
  loading.value = !quiet
  if (!quiet) error.value = ''
  try {
    const inbox = tab.value === 'inbox'
    const params = { page: targetPage, page_size: pageSize.value, q: keyword.value.trim() }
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
      unreadCount.value = data.unread_count || 0
      retentionDays.value = data.retention_days ?? retentionDays.value
    } else {
      unmatchedCount.value = data.unmatched_count || 0
      unmatchedEvents.value = data.unmatched_events || []
      listInbox({ page_size: 1 }).then(r => {
        if (current()) unreadCount.value = r.unread_count || 0
      }).catch(() => {})
    }
    if (!items.value.some(row => row.id === expandedId.value)) expandedId.value = null
    error.value = ''
    stale.value = false
    if (requestedId !== null) {
      const id = requestedId
      requestedId = null
      // 工作台显示最新四条。只展开准确匹配的消息，不自动提交已读。
      if (inbox && targetPage === 1 && !keyword.value && !unreadOnly.value) {
        if (items.value.some(row => row.id === id)) {
          expandedId.value = id
          await nextTick()
          if (current()) msgList.value?.querySelector('[data-message-id="' + id + '"]')?.scrollIntoView({ block: 'center' })
        } else {
          notices.set('该消息已不在首页，请通过搜索查找', 'warn')
        }
      }
    }
  } catch (e) {
    if (!current()) return
    if (quiet && items.value.length) { stale.value = true; return }
    error.value = errText(e, tab.value === 'inbox' ? '收件箱加载失败' : '发送记录加载失败')
    items.value = []
    total.value = 0
    pages.value = 0
  } finally {
    if (current()) { loading.value = false; inFlight = false }
  }
}

function switchTab(next) {
  if (tab.value === next) return
  requestedId = null
  items.value = []
  expandedId.value = null
  tab.value = next
  keyword.value = ''
  reload(1)
}

let searchTimer = null
watch(keyword, () => {
  clearTimeout(searchTimer)
  // 会话已失效时不再发请求（清理把 keyword 置空也会触发本 watch）
  if (authStore.status === 'guest') return
  searchTimer = setTimeout(() => reload(1), 400)
})

async function composeSms(item = null) {
  if (composing.value || authStore.status !== 'authed') return
  const draft = item ? makeReplyDraft(tab.value, item) : null
  if (item && (!draft || sending.value)) return
  const generation = session
  composing.value = true
  let cancel = () => {}
  try {
    if (draft && (toPhone.value || content.value)) {
      const replace = await dialog.confirm({
        title: '替换当前短信草稿？',
        message: smsPending.value === 'unknown'
          ? '上一条发送结果未确认。替换草稿前建议先核对发送记录，避免重复发送。'
          : '将替换编辑框中的收件人和正文。进入编辑后，仍需手动点击发送。',
        confirmText: '替换并编辑',
        cancelText: '保留草稿'
      })
      if (!replace || generation !== session || sending.value) return
    }
    cancel = stageReplyDraft(draft)
    const failure = await router.push({ path: '/dashboard', query: { compose: 'sms' } })
    if (failure || router.currentRoute.value.path !== '/dashboard') cancel()
  } catch {
    cancel()
    if (generation === session) notices.set('暂时无法打开短信编辑，请重试', 'err')
  } finally {
    composing.value = false
  }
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
  marking.value = false
  stale.value = false
  clearTimeout(searchTimer)
  tab.value = 'inbox'
  items.value = []
  total.value = 0
  page.value = 1
  pages.value = 0
  keyword.value = ''
  unreadOnly.value = false
  requestedId = null
  statusFilter.value = ''
  unreadCount.value = 0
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

async function updateRead(item) {
  if (marking.value) return
  const generation = session
  marking.value = true
  try {
    const data = item ? await markInboxRead(item.id) : await markAllInboxRead()
    if (generation !== session) return
    if (Number.isFinite(data.unread_count)) unreadCount.value = data.unread_count
    if (tab.value === 'inbox') {
      for (const row of items.value) {
        if (!item || row.id === item.id) row.is_read = true
      }
      if (unreadOnly.value || inFlight || !item) await reload(item ? page.value : 1)
    }
  } catch (e) {
    if (generation === session) error.value = errText(e, '标记已读失败')
  } finally {
    if (generation === session) marking.value = false
  }
}

async function toggleItem(item) {
  expandedId.value = expandedId.value === item.id ? null : item.id
  if (tab.value === 'inbox' && !item.is_read) await updateRead(item)
}

onMounted(() => {
  if (initialTarget.unread || requestedId !== null) {
    const query = { ...router.currentRoute.value.query }
    delete query.unread
    delete query.messageId
    router.replace({ path: '/inbox', query })
  }
  reload(1)
  stopPoll = startVisiblePoll(() => {
    if (!inFlight && !marking.value) reload(page.value, true)
  }, 10000)
})
</script>

<style scoped>
.unread-badge, .unmatched-badge {
  display: inline-block; min-width: 18px; padding: 0 5px; margin-left: 6px;
  border-radius: 9px; font-size: 11px; line-height: 18px; text-align: center;
  background: var(--danger, #dc2626); color: #fff; vertical-align: 1px;
}
.unmatched-badge { background: var(--warning, #d97706); }
.unread-toggle { display: inline-flex; align-items: center; gap: 6px; color: var(--text-muted); font-size: 14px; }
.retention-hint { color: var(--text-muted); font-size: 12px; margin: 0 0 12px; }
.unmatched-box {
  border: 1px solid var(--warning, #d97706); border-radius: var(--radius-md, 10px);
  padding: 12px 14px; margin-bottom: 14px; font-size: 13px;
  background: var(--bg-card); color: var(--text-primary);
}
.unmatched-list { margin: 8px 0 0; padding-left: 18px; color: var(--text-muted); }
.unmatched-list li { margin: 3px 0; word-break: break-all; }
.inbox-error {
  display: flex; align-items: center; justify-content: space-between; gap: 12px;
  border: 1px solid var(--danger, #dc2626); border-radius: var(--radius-md, 10px);
  padding: 12px 14px; background: var(--bg-card); color: var(--danger, #dc2626);
}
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
.msg-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.toolbar-btn.compose-btn { color: var(--on-primary); background: var(--primary); border-color: transparent; }
.toolbar-btn.compose-btn:hover:not(:disabled) { background: var(--primary-dark); }
.reply-btn { color: var(--primary); background: var(--primary-glow); border-color: transparent; }
.part-list { display: flex; flex-wrap: wrap; gap: 6px; max-width: 100%; }
.part-summary { color: var(--text-muted); font-size: 13px; }
.part-list .status-pill { white-space: normal; overflow-wrap: anywhere; }
.msg-main > span { max-width: 100%; overflow-wrap: anywhere; }
.retention-hint span { color: var(--warning); }
@media (max-width: 640px) {
  .msg-time { margin-left: 0; width: 100%; }
  .msg-item { flex-direction: column; }
  .msg-main { width: 100%; }
  .msg-actions { width: 100%; justify-content: flex-end; }
  .toolbar-btn { min-height: 44px; padding: 6px 12px; }
  .toolbar-left, .toolbar-right { width: 100%; }
  .search-input { flex: 1; min-width: 0; }
}

.modern .local-refresh { display:none }
.modern .unread-toggle { color:var(--text-secondary); cursor:pointer; min-height:42px }
.modern .unread-toggle input { width:16px; height:16px; accent-color:var(--primary) }
.modern .toolbar-left { align-items:center }
.modern .toolbar :is(input.search-input,select,button) { min-height:42px }
.modern .compose-btn { color:white; background:#007959 }
.modern .compose-btn:hover:enabled { background:#00634b }
.modern .msg-item { border-radius:15px; padding:16px 18px; align-items:center; border-left-width:1px }
.modern .msg-item:focus-within { border-color:var(--primary) }
.modern .msg-main { gap:7px }
.modern .msg-head { width:100% }
.modern .msg-time { width:auto; margin-left:auto; font-variant-numeric:tabular-nums }
.modern .msg-content { line-height:1.65 }
.modern .msg-actions button { min-height:40px }
.modern .msg-actions { flex-shrink:0 }
.modern .reply-btn:hover:enabled { border-color:var(--primary) }
@media(max-width:780px) {
  .modern .tab-bar { display:flex; margin-bottom:12px }
  .modern .tab-btn { flex:1; min-height:40px; padding:6px }
  .modern .toolbar { gap:8px; margin-bottom:10px }
  .modern .toolbar-left { gap:8px; flex-wrap:nowrap }
  .modern .search-input { min-width:0; padding-right:6px }
  .modern .unread-toggle { flex:none; font-size:13px }
  .modern .toolbar-right button { flex:1 }
  .modern .msg-item { padding:14px }
}
@media(max-width:640px) {
  .modern .msg-actions { gap:8px }
  .modern .msg-actions button { min-width:76px }
  .modern .msg-actions button:not(.reply-btn) { border-color:transparent; color:var(--text-secondary) }
}
</style>
