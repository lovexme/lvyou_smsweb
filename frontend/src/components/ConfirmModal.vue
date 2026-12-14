<template>
  <div v-if="confirmState" class="modal-overlay" @click.self="cancel">
    <div class="modal modal-sm" role="alertdialog" aria-modal="true" :aria-label="confirmState.title">
      <div class="modal-header">
        <h3>{{ confirmState.title }}</h3>
        <button type="button" class="modal-close" aria-label="关闭" @click="cancel">×</button>
      </div>
      <div v-if="confirmState.message" class="modal-body">
        <p class="confirm-message">{{ confirmState.message }}</p>
      </div>
      <div class="modal-footer">
        <button ref="cancelBtnRef" type="button" class="btn-cancel" @click="cancel">{{ confirmState.cancelText }}</button>
        <button
          ref="confirmBtnRef"
          :class="confirmState.danger ? 'btn-confirm danger-btn' : 'btn-confirm'"
          @click="confirm"
        >{{ confirmState.confirmText }}</button>
      </div>
    </div>
  </div>
</template>

<script setup>
import { nextTick, onMounted, onBeforeUnmount, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'

import { useDialogStore } from '../stores/dialog'

const dialogStore = useDialogStore()
const { confirmState } = storeToRefs(dialogStore)
const confirmBtnRef = ref(null)
const cancelBtnRef = ref(null)

watch(confirmState, next => {
  if (next) {
    // FIX(P2#6): focus the primary button when the dialog opens so
    // Enter accepts and Esc / overlay click cancels -- closest we can
    // get to native confirm() ergonomics without a focus trap library.
    // danger 确认焦点给「取消」：Enter 默认不触发破坏性动作，
    // 与普通确认（焦点给主按钮）区分。
    const target = next.danger ? cancelBtnRef.value : confirmBtnRef.value
    nextTick(() => target && target.focus())
  }
})

function confirm() {
  dialogStore._resolveConfirm(true)
}

function cancel() {
  dialogStore._resolveConfirm(false)
}

// FIX(P2#6, Devin Review #7): Esc is intercepted globally because it
// unambiguously means "cancel". Enter is intentionally NOT handled here:
// the confirm button is auto-focused on open, and the browser's native
// Enter-on-focused-button behaviour means Enter still confirms for the
// happy path. If the user Tabs to Cancel and presses Enter, the native
// button activation correctly cancels instead -- a global Enter handler
// would have stolen that and confirmed the destructive action.
function onKeydown(e) {
  if (!confirmState.value) return
  if (e.key === 'Escape') {
    e.preventDefault()
    cancel()
  }
}

onMounted(() => window.addEventListener('keydown', onKeydown))
onBeforeUnmount(() => window.removeEventListener('keydown', onKeydown))
</script>

<style scoped>
.confirm-message { white-space: pre-line; line-height: 1.5; margin: 0; }
</style>
