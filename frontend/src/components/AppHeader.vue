<template>
  <template v-if="layout.mode==='modern'">
    <header class="desk-head">
      <h1>{{ pageTitle || titles[$route.name] || '绿邮' }}</h1>
      <slot>
        <template v-if="showScan">
          <button v-if="!scanning" type="button" class="scan-primary" @click="emit('scan')">扫描</button>
          <button v-else type="button" class="header-btn" :disabled="cancelling" @click="emit('cancel-scan')">
            <span class="spinner spinner-sm" aria-hidden="true"></span>
            {{ cancelling ? '取消中...' : '取消扫描' }}
          </button>
        </template>
        <button v-if="showRefresh" :disabled="loading" title="刷新" aria-label="刷新" @click="emit('refresh')">
          <DeskIcon name="refresh" :class="{rotating:loading}"/>
        </button>
      </slot>
      <details ref="menu" @keydown.esc="closeMenu">
        <summary aria-label="更多操作" title="更多操作"><DeskIcon name="more"/></summary>
        <div class="desk-menu" @click="closeMenu">
          <LayoutPicker/>
          <button @click="emit('toggle-theme')">{{isDark?'浅色':'深色'}}模式</button>
          <button v-if="$slots.default && showRefresh" :disabled="loading" @click="emit('refresh')">刷新数据</button>
          <router-link v-for="(name,key) in tabs" :key="key" :to="{path:'/operations',query:{tab:key}}">{{name}}</router-link>
          <router-link to="/events?tab=calls">通话中心</router-link>
          <router-link to="/push-setup">推送接入</router-link>
          <router-link to="/settings">设置</router-link>
          <button class="header-btn logout" @click="emit('logout')">退出</button>
        </div>
      </details>
    </header>
    <span v-if="scanning && scanStatus" class="scan-progress" aria-live="polite">
      扫描中：已探测 {{ scanStatus.probed ?? scanStatus.scanned ?? 0 }}/{{ scanStatus.total ?? scanStatus.total_ips ?? 0 }}，
      发现 {{ scanStatus.found || 0 }} 台，失败 {{ scanStatus.failed || 0 }}
    </span>
  </template>
  <header v-else class="header">
    <div class="header-left">
      <div class="logo" aria-hidden="true">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8">
          <rect x="2" y="5" width="20" height="14" rx="3"/>
          <path d="m3 7 9 6 9-6"/>
        </svg>
      </div>
      <div class="header-title">
        <h1>绿邮</h1><p>设备控制台</p>
      </div>
    </div>
    <!-- v1.2 D 路：全站导航。收件箱未读角标调 /api/inbox?page_size=1
         取 unread_count，失败静默（不弹提示、不显示假角标）。 -->
    <nav class="header-nav" aria-label="主导航">
      <router-link class="header-nav-link" to="/dashboard">设备</router-link>
      <router-link class="header-nav-link" to="/numbers">号码</router-link>
      <router-link class="header-nav-link" to="/inbox">
        收件箱
        <span v-if="unreadBadge" class="nav-badge" :aria-label="`未读 ${unreadCount} 条`">{{ unreadBadge }}</span>
      </router-link>
      <router-link class="header-nav-link" to="/events">事件中心</router-link>
      <router-link class="header-nav-link" to="/push-setup">推送接入</router-link>
      <router-link class="header-nav-link" to="/operations">运维</router-link>
    </nav>
    <LayoutPicker />
    <div class="header-right">
      <span v-if="scanning && scanStatus" class="scan-progress" aria-live="polite">
        扫描中：已探测 {{ scanStatus.probed ?? scanStatus.scanned ?? 0 }}/{{ scanStatus.total ?? scanStatus.total_ips ?? 0 }}，
        发现 {{ scanStatus.found || 0 }} 台，失败 {{ scanStatus.failed || 0 }}
      </span>
      <button
        type="button"
        class="header-btn icon-btn"
        :aria-label="isDark ? '切换到浅色模式' : '切换到深色模式'"
        :title="isDark ? '切换到浅色模式' : '切换到深色模式'"
        @click="emit('toggle-theme')"
      >
        <svg v-if="isDark" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" width="18" height="18" aria-hidden="true">
          <circle cx="12" cy="12" r="5"/><path d="M12 1v2M12 21v2M4.22 4.22l1.42 1.42M18.36 18.36l1.42 1.42M1 12h2M21 12h2M4.22 19.78l1.42-1.42M18.36 5.64l1.42-1.42"/>
        </svg>
        <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" width="18" height="18" aria-hidden="true">
          <path d="M21 12.79A9 9 0 1111.21 3 7 7 0 0021 12.79z"/>
        </svg>
      </button>
      <button type="button" class="header-btn icon-btn" aria-label="设置" title="设置" @click="emit('open-settings')">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" width="18" height="18" aria-hidden="true">
          <circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 00.33 1.82l.06.06a2 2 0 010 2.83 2 2 0 01-2.83 0l-.06-.06a1.65 1.65 0 00-1.82-.33 1.65 1.65 0 00-1 1.51V21a2 2 0 01-2 2 2 2 0 01-2-2v-.09A1.65 1.65 0 009 19.4a1.65 1.65 0 00-1.82.33l-.06.06a2 2 0 01-2.83 0 2 2 0 010-2.83l.06-.06a1.65 1.65 0 00.33-1.82 1.65 1.65 0 00-1.51-1H3a2 2 0 01-2-2 2 2 0 012-2h.09A1.65 1.65 0 004.6 9a1.65 1.65 0 00-.33-1.82l-.06-.06a2 2 0 010-2.83 2 2 0 012.83 0l.06.06a1.65 1.65 0 001.82.33H9a1.65 1.65 0 001-1.51V3a2 2 0 012-2 2 2 0 012 2v.09a1.65 1.65 0 001 1.51 1.65 1.65 0 001.82-.33l.06-.06a2 2 0 012.83 0 2 2 0 010 2.83l-.06.06a1.65 1.65 0 00-.33 1.82V9a1.65 1.65 0 001.51 1H21a2 2 0 012 2 2 2 0 01-2 2h-.09a1.65 1.65 0 00-1.51 1z"/>
        </svg>
      </button>
      <template v-if="showScan">
        <button v-if="!scanning" type="button" class="header-btn primary" @click="emit('scan')">扫描</button>
        <button v-else type="button" class="header-btn" :disabled="cancelling" @click="emit('cancel-scan')">
          <span class="spinner spinner-sm" aria-hidden="true"></span>
          {{ cancelling ? '取消中...' : '取消扫描' }}
        </button>
      </template>
      <button v-if="showRefresh" type="button" class="header-btn" :disabled="loading" @click="emit('refresh')">
        {{ loading ? '刷新中...' : '刷新' }}
      </button>
      <button type="button" class="header-btn logout" @click="emit('logout')">退出</button>
    </div>
  </header>
</template>

<script setup>
import LayoutPicker from './LayoutPicker.vue'
import { watch, computed, onMounted, onUnmounted, ref } from 'vue'
import { startVisiblePoll } from '../utils/inbox54'

import { api } from '../api/client'
import { registerSessionReset } from '../utils/sessionReset'

import DeskIcon from './DeskIcon.vue'
import { useLayout } from '../composables/useLayout'
const layout = useLayout()
const titles = {Dashboard:'设备管理',Numbers:'号码管理',Inbox:'短信中心',Events:'事件中心',PushSetup:'推送接入'}
const tabs = {overview:'工作台',alerts:'设备告警',tasks:'批量任务',backups:'配置备份',database:'数据库备份',timeline:'设备时间线'}
const menu = ref(null)
function closeMenu() {
  if (menu.value) menu.value.open=false
}
function dismiss(event) {
  if (menu.value && !menu.value.contains(event.target)) menu.value.open=false
}
onMounted(()=>document.addEventListener('click',dismiss))
onUnmounted(()=>document.removeEventListener('click',dismiss))

const props = defineProps({
  pageTitle: String,
  unreadTotal: { type: Number, default: null },
  loading: { type: Boolean, default: false },
  scanning: { type: Boolean, default: false },
  cancelling: { type: Boolean, default: false },
  scanStatus: { type: Object, default: null },
  isDark: { type: Boolean, default: true },
  // 非设备页（如推送接入）可隐藏扫描，避免点了没反应的死按钮；
  // 刷新保留，由页面决定刷新什么。
  showScan: { type: Boolean, default: true },
  showRefresh: { type: Boolean, default: true }
})

const emit = defineEmits(['scan', 'cancel-scan', 'refresh', 'logout', 'toggle-theme', 'open-settings', 'unread'])

const badgeCount = ref(null)
const unreadCount = computed(() => props.unreadTotal ?? badgeCount.value)
const unreadBadge = computed(() => {
  const n = unreadCount.value
  if (!Number.isFinite(n) || n <= 0) return ''
  return n > 99 ? '99+' : String(n)
})

watch(unreadCount, n => emit('unread', n), { immediate: true })
let unreadSeq = 0
let busy = false
async function loadUnread() {
  if (props.unreadTotal != null || busy) return
  busy = true
  const seq = ++unreadSeq
  try {
    const resp = await api.get('/api/inbox', { params: { page_size: 1 }, timeout: 15000 })
    if (seq !== unreadSeq) return
    const n = Number(resp && resp.data && resp.data.unread_count)
    badgeCount.value = Number.isFinite(n) && n >= 0 ? n : null
  } catch {
    // 角标失败静默：收件箱未就绪/网络异常都不打扰当前页，
    // 也不保留旧角标冒充最新未读数。
    if (seq === unreadSeq) badgeCount.value = null
  } finally {
    busy = false
  }
}

let stopPoll
function clearBadge() {
  stopPoll?.()
  unreadSeq++
  badgeCount.value = null
}
const unregister = registerSessionReset(clearBadge)
onUnmounted(() => { clearBadge(); unregister() })

onMounted(() => {
  if (props.unreadTotal != null) return
  loadUnread()
  stopPoll = startVisiblePoll(loadUnread, 30000)
})
</script>

<style scoped>
.scan-progress {
  align-self: center;
  font-size: 13px;
  color: var(--text-muted);
}
@media (max-width: 640px) {
  .header-nav { display: grid; grid-template-columns: repeat(3, minmax(0,1fr)); }
  .header-nav-link { justify-content: center; padding: 8px 2px; min-height: 40px; text-align: center; }
  .nav-badge { margin-left: 2px; }
}
</style>
