// 全局确认/输入弹窗 store（原版结构保留）：promise 式 confirm/prompt，
// 由 ConfirmModal/PromptModal 渲染。阶段3硬化：confirm 与 prompt 互斥，
// 新弹窗打开时旧 promise 以「取消」收尾，永不悬挂；isDialogOpen 供
// 快捷键等判断弹窗打开中不得拦截输入。
import { defineStore } from 'pinia'
import { computed, ref } from 'vue'

export const useDialogStore = defineStore('dialog', () => {
  const confirmState = ref(null) // { title, message, confirmText, cancelText, danger, _resolve }
  const promptState = ref(null) // { title, label, defaultValue, placeholder, confirmText, cancelText, _resolve, value }

  const isDialogOpen = computed(() => Boolean(confirmState.value || promptState.value))

  function _cancelPending() {
    if (confirmState.value && confirmState.value._resolve) {
      confirmState.value._resolve(false)
    }
    if (promptState.value && promptState.value._resolve) {
      promptState.value._resolve(null)
    }
    confirmState.value = null
    promptState.value = null
  }

  function confirm({
    title = '确认',
    message = '',
    confirmText = '确定',
    cancelText = '取消',
    danger = false
  } = {}) {
    _cancelPending()
    return new Promise(resolve => {
      confirmState.value = {
        title, message, confirmText, cancelText, danger,
        _resolve: resolve
      }
    })
  }

  function _resolveConfirm(answer) {
    const state = confirmState.value
    confirmState.value = null
    if (state && state._resolve) state._resolve(answer)
  }

  function prompt({
    title = '请输入',
    label = '',
    defaultValue = '',
    placeholder = '',
    confirmText = '确定',
    cancelText = '取消'
  } = {}) {
    _cancelPending()
    return new Promise(resolve => {
      promptState.value = {
        title, label, defaultValue, placeholder,
        confirmText, cancelText,
        value: defaultValue,
        _resolve: resolve
      }
    })
  }

  function _resolvePrompt(value) {
    const state = promptState.value
    promptState.value = null
    if (state && state._resolve) state._resolve(value)
  }

  // P1-14 会话失效/登出：待确认/输入弹窗以取消收尾并清状态，
  // prompt 输入值（可能含敏感文本）不跨会话残留。
  function reset() {
    _cancelPending()
  }

  return {
    confirmState,
    promptState,
    isDialogOpen,
    confirm,
    prompt,
    reset,
    _resolveConfirm,
    _resolvePrompt
  }
})
