// 全局快捷发送（短信/拨号）面板状态。用模块级 ref 而非 pinia store：
// AppHeader 会被无 pinia 的渲染测试直接挂载，store 会抛 getActivePinia。
import { ref } from 'vue'

export const quickSendVisible = ref(false)
export const quickSendPrefill = ref(null)

// prefill: { mode, sender, dialSender, toPhone, dialPhone, content } 均可选
export function openQuickSend(prefill = null) {
  quickSendPrefill.value = prefill
  quickSendVisible.value = true
}

export function closeQuickSend() {
  quickSendVisible.value = false
  quickSendPrefill.value = null
}
