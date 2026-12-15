<script setup>
import { onMounted, watch } from 'vue'
import { storeToRefs } from 'pinia'
import WorkspaceNav from './components/WorkspaceNav.vue'
import { useLayout } from './composables/useLayout'
import NoticeBar from './components/NoticeBar.vue'
import ConfirmModal from './components/ConfirmModal.vue'
import PromptModal from './components/PromptModal.vue'
import { useAuthStore } from './stores'
import { useTheme } from './composables/useTheme'
import { useDetail } from './composables/useDetail'

const { loadTheme } = useTheme()
const layout = useLayout()
const authStore = useAuthStore()
const { status } = storeToRefs(authStore)
const { closeDetailModal } = useDetail()

// F1/F2：会话失效时关掉详情弹窗并清其数据（设备/WiFi/stat/card/
// http-log 不残留到下一次登录）；NoticeBar/Confirm/Prompt 挂 App 根，
// 任意页面（含登录/设置/号码页）的提示与确认框都可见可用。
watch(status, next => {
  if (next === 'guest') closeDetailModal()
})

onMounted(() => {
  loadTheme()
})
</script>

<template>
  <div class="app" :class="{ modern: status === 'authed' && layout.mode === 'modern' }">
    <WorkspaceNav v-if="status === 'authed' && layout.mode === 'modern'" />
    <NoticeBar />
    <router-view v-slot="{ Component }">
      <transition name="fade" mode="out-in">
        <component :is="Component" />
      </transition>
    </router-view>
    <ConfirmModal />
    <PromptModal />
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
