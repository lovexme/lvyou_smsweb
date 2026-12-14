<template>
  <!-- F2：挂 App 根，aria-live 播报；自动消失在 notice store -->
  <div
    v-if="displayText"
    class="notice-bar notice-bar-root"
    :class="'notice-' + displayType"
    :role="displayType === 'err' ? 'alert' : 'status'"
    :aria-live="displayType === 'err' ? 'assertive' : 'polite'"
  >
    <span>{{ displayText }}</span>
    <button class="notice-close" aria-label="关闭提示" @click="close">×</button>
  </div>
</template>

<script setup>
import { computed } from 'vue'
import { storeToRefs } from 'pinia'
import { useNoticeStore } from '../stores/notice'

const props = defineProps({
  // 兼容旧调用形态；不传则直接读 notice store
  notice: { type: Object, default: null }
})
const emit = defineEmits(['close'])

const noticeStore = useNoticeStore()
const { text, type } = storeToRefs(noticeStore)

const displayText = computed(() => (props.notice ? props.notice.text : text.value))
const displayType = computed(() => (props.notice ? props.notice.type : type.value) || 'info')

function close() {
  noticeStore.clear()
  emit('close')
}
</script>

<style scoped>
.notice-bar-root {
  position: fixed;
  top: 16px;
  left: 50%;
  transform: translateX(-50%);
  z-index: 2000;
  width: max-content;
  max-width: min(92vw, 640px);
  margin-bottom: 0;
  box-shadow: var(--shadow-lg);
  gap: 16px;
}
</style>
