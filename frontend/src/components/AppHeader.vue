<template>
  <header class="header app-header">
    <div class="header-left">
      <img class="logo" src="../assets/lvyou.svg" width="40" height="40" alt="" />
      <h1>绿邮<span>控制台</span></h1>
    </div>
    <nav class="header-nav" aria-label="主导航">
      <router-link
        v-for="item in navigation" :key="item.to" :to="item.to" class="header-nav-link"
        :aria-label="item.icon === 'inbox' && unreadBadge ? '收件箱，未读 ' + unreadCount + ' 条' : item.label"
      >
        <AppIcon :name="item.icon" />
        <span>{{ item.label }}</span>
        <span v-if="item.icon === 'inbox' && unreadBadge" class="nav-badge" aria-hidden="true">{{ unreadBadge }}</span>
      </router-link>
    </nav>
    <div class="header-right">
      <button v-if="showQuickSend" type="button" class="header-btn" aria-label="快捷发送" title="快捷发送" @click="openQuickSend">
        <AppIcon name="send" :size="18" /><span class="action-text">发送</span>
      </button>
      <button type="button" class="header-btn icon-btn" :aria-label="themeLabel" :title="themeLabel" @click="emit('toggle-theme')">
        <AppIcon :name="isDark ? 'sun' : 'moon'" />
      </button>
      <button type="button" class="header-btn icon-btn" aria-label="设置" title="设置" @click="emit('open-settings')">
        <AppIcon name="settings" />
      </button>
      <template v-if="showScan">
        <button v-if="!scanning" type="button" class="header-btn scan-btn" @click="emit('scan')">
          <AppIcon name="scan" :size="18" />扫描
        </button>
        <button v-else type="button" class="header-btn scan-btn"
          :disabled="cancelling || scanStatus?.status !== 'running'" :aria-label="cancelLabel" @click="emit('cancel-scan')">
          <span class="spinner spinner-sm" aria-hidden="true"></span>
          {{ cancelLabel }}
        </button>
      </template>
      <button v-if="showRefresh" type="button" class="header-btn refresh-btn" :disabled="loading" :aria-busy="loading"
        :aria-label="loading ? '刷新中' : '刷新'" title="刷新" @click="emit('refresh')">
        <AppIcon name="refresh" :class="{ rotating: loading }" :size="18" />
        <span class="action-text">{{ loading ? '刷新中' : '刷新' }}</span>
      </button>
      <button type="button" class="header-btn logout" aria-label="退出" title="退出" @click="emit('logout')">
        <AppIcon name="exit" :size="18" /><span class="action-text">退出</span>
      </button>
    </div>
    <div v-if="scanning && scanStatus" class="scan-progress" aria-live="polite">
      {{ scanStatus.status === 'saving' ? '正在保存' : '扫描中' }} {{ scanStatus.cidr }}
      · {{ scanStatus.probed ?? scanStatus.scanned ?? 0 }}/{{ scanStatus.total ?? scanStatus.total_ips ?? 0 }}
      · 发现 {{ scanStatus.found || 0 }} 台
    </div>
  </header>
</template>

<script setup>
import { computed, onMounted, onUnmounted, watch } from 'vue'
import { useRoute } from 'vue-router'
import AppIcon from './AppIcon.vue'
import { startVisiblePoll } from '../utils/inbox54'

import { api } from '../api/client'
import { openQuickSend as openQuickSendPanel } from '../utils/quickSend'
import { registerSessionReset } from '../utils/sessionReset'
import { headerUnread, refreshHeaderUnread, setHeaderUnread } from '../utils/headerUnread'
import { trackUnread, resetSmsNotifyBaseline, loadSmsNotifyEnabled, showSmsNotification } from '../utils/smsNotify'

const navigation = [
  { to: '/dashboard', label: '设备', icon: 'devices' },
  { to: '/numbers', label: '号码', icon: 'numbers' },
  { to: '/inbox', label: '收件箱', icon: 'inbox' },
  { to: '/events', label: '事件中心', icon: 'events' },
  { to: '/operations', label: '运维', icon: 'operations' }
]

const props = defineProps({
  unreadTotal: { type: Number, default: null },
  providesUnread: { type: Boolean, default: false },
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

const emit = defineEmits(['scan', 'cancel-scan', 'refresh', 'logout', 'toggle-theme', 'open-settings'])

// 设备页本身就有发送面板，其它页面从顶栏打开同一个快捷发送弹窗。
const route = useRoute()
const showQuickSend = computed(() => !['/', '/dashboard'].includes(route?.path ?? '/'))
function openQuickSend() {
  openQuickSendPanel()
}

const themeLabel = computed(() => props.isDark ? '切换到浅色模式' : '切换到深色模式')
const cancelLabel = computed(() =>
  props.scanStatus?.status === 'saving' ? '正在保存' : props.cancelling ? '取消中' : '取消扫描'
)
const unreadCount = computed(() => props.unreadTotal ?? headerUnread.value)
watch(() => props.unreadTotal, setHeaderUnread, { immediate: true })
const unreadBadge = computed(() => {
  const n = unreadCount.value
  if (!Number.isFinite(n) || n <= 0) return ''
  return n > 99 ? '99+' : String(n)
})

function loadUnread() {
  if (props.providesUnread || props.unreadTotal != null) return
  return refreshHeaderUnread(async () => {
    const resp = await api.get('/api/inbox', { params: { page_size: 1 }, timeout: 15000 })
    const count = resp?.data?.unread_count
    const delta = trackUnread(count)
    if (delta > 0 && loadSmsNotifyEnabled()) showSmsNotification(delta, count)
    return count
  })
}

let stopPoll
function stopUnread() { stopPoll?.() }
const unregister = registerSessionReset(stopUnread)
onUnmounted(() => { stopUnread(); unregister() })

onMounted(() => {
  if (props.providesUnread || props.unreadTotal != null) return
  resetSmsNotifyBaseline()
  loadUnread()
  stopPoll = startVisiblePoll(loadUnread, 30000)
})
</script>
