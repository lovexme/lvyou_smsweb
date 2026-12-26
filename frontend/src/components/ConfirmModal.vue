<template>
  <div v-if="confirmState" class="modal-overlay" @click.self="cancel">
    <div ref="dialogRef" class="modal modal-sm" role="alertdialog" tabindex="-1" aria-modal="true" :aria-label="confirmState.title">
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
          ref="confirmBtnRef" type="button"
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
const dialogRef = ref(null)
const confirmBtnRef = ref(null)
const cancelBtnRef = ref(null)
let previousFocus = null

watch(confirmState, (next, previous) => {
  if (next) {
    if (!previous) previousFocus = document.activeElement
    nextTick(() => {
      // v-if renders the new buttons after the watch callback. Don't
      // capture a null ref (or focus a replaced dialog) before that render.
      if (confirmState.value !== next) return
      const target = next.danger ? cancelBtnRef.value : confirmBtnRef.value
      ;(target || dialogRef.value)?.focus()
    })
  } else {
    const target = previousFocus
    previousFocus = null
    nextTick(() => {
      // An action can open a prompt or navigate to another view. Never
      // steal focus from that prompt/view or a detached opener.
      if (!dialogStore.isDialogOpen && target?.isConnected &&
          document.activeElement === document.body) target.focus()
    })
  }
}, { immediate: true })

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
  if (e.defaultPrevented || !confirmState.value) return
  if (e.key === 'Escape') {
    e.preventDefault()
    e.stopPropagation()
    cancel()
    return
  }
  if (e.key !== 'Tab' || !dialogRef.value) return
  const buttons = [...dialogRef.value.querySelectorAll('button:not([disabled])')]
  const focused = buttons.indexOf(document.activeElement)
  if (!buttons.length) {
    e.preventDefault()
    dialogRef.value.focus()
  } else if (focused === -1 || (e.shiftKey ? focused === 0 : focused === buttons.length - 1)) {
    e.preventDefault()
    buttons[e.shiftKey ? buttons.length - 1 : 0].focus()
  }
}

onMounted(() => window.addEventListener('keydown', onKeydown))
onBeforeUnmount(() => window.removeEventListener('keydown', onKeydown))
</script>

<style scoped>
.confirm-message { white-space: pre-line; overflow-wrap: anywhere; line-height: 1.5; margin: 0; }
</style>
