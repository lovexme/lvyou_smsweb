// 全局提示 store。NoticeBar 挂 App 根渲染（F2）；自动消失：
// ok/info 3s、warn/err 5s，可手动关（frontend-deploy §2.3 F2）。
import { defineStore } from 'pinia'
import { ref } from 'vue'

const AUTO_DISMISS_MS = { ok: 3000, info: 3000, warn: 5000, err: 5000 }

export const useNoticeStore = defineStore('notice', () => {
  const text = ref('')
  const type = ref('info')
  let timer = null
  let seq = 0

  function _stopTimer() {
    if (timer !== null) {
      clearTimeout(timer)
      timer = null
    }
  }

  function set(nextText, nextType = 'info') {
    text.value = nextText
    type.value = nextType
    _stopTimer()
    if (!nextText) return
    const mySeq = ++seq
    const ms = AUTO_DISMISS_MS[nextType] ?? 3000
    timer = setTimeout(() => {
      // seq 守卫：旧定时器不得清掉后来设置的新提示
      if (mySeq === seq) clear()
    }, ms)
  }

  function clear() {
    _stopTimer()
    seq++
    text.value = ''
    type.value = 'info'
  }

  return { text, type, set, clear }
})
