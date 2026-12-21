<script setup>
import { onMounted, onUnmounted, watch } from 'vue'
import { useRoute } from 'vue-router'
import { useOperationsStore } from './stores/operations'
import { registerSessionReset } from './utils/sessionReset'
import { storeToRefs } from 'pinia'
import NoticeBar from './components/NoticeBar.vue'
import ConfirmModal from './components/ConfirmModal.vue'
import PromptModal from './components/PromptModal.vue'
import ScanTargetDialog from './components/ScanTargetDialog.vue'
import { useAuthStore, useScanStore } from './stores'
import { useTheme } from './composables/useTheme'
import { useDetail } from './composables/useDetail'

const { loadTheme } = useTheme()
const authStore = useAuthStore()
const scan = useScanStore()
const { status } = storeToRefs(authStore)
const { closeDetailModal } = useDetail()

// F1/F2：会话失效时关掉详情弹窗并清其数据（设备/WiFi/stat/card/
// http-log 不残留到下一次登录）；NoticeBar/Confirm/Prompt 挂 App 根，
// 任意页面（含登录/设置/号码页）的提示与确认框都可见可用。
watch(status, next => {
  if (next === 'guest') closeDetailModal()
})

const route = useRoute()
const ops = useOperationsStore()
const unregister = registerSessionReset(ops.reset)
watch([
  () => status.value === 'authed' && route.meta.requiresAuth ? authStore.username : null,
  () => route.name === 'Operations'
], ([user, full]) => ops.activate(user, full), { immediate: true })

let timer
function resume() { if (!document.hidden) ops.poll() }
onMounted(() => {
  loadTheme()
  timer = setInterval(ops.poll, 20000)
  document.addEventListener('visibilitychange', resume)
})
onUnmounted(() => {
  clearInterval(timer)
  document.removeEventListener('visibilitychange', resume)
  unregister()
  ops.reset()
})
</script>

<template>
  <div class="app">
    <NoticeBar />
    <router-view v-slot="{ Component }">
      <transition name="fade" mode="out-in">
        <component :is="Component" />
      </transition>
    </router-view>
    <ConfirmModal />
    <PromptModal />
    <ScanTargetDialog v-if="scan.choosing && authStore.authed" />
  </div>
</template>

<style>
.fade-enter-active,
.fade-leave-active {
  transition: opacity 0.2s ease;
}
.fade-enter-from,
.fade-leave-to {
  opacity: 0;
}
</style>
