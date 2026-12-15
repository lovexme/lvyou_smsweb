import { reactive, watch } from 'vue'
import { parseLayout } from '../utils/layout.js'

const key = 'lvyou.layout.v1'
let saved
try { saved = localStorage.getItem(key) } catch { /* optional */ }

// Only UI preferences persist. Never save selections, numbers or drafts here.
const layout = reactive(parseLayout(saved))
watch(layout, value => {
  try {
    localStorage.setItem(key, JSON.stringify({
      mode: value.mode, density: value.density, collapsed: value.collapsed
    }))
  } catch { /* session only */ }
}, { flush: 'sync' })

// 跨标签页同步：其他标签页改了偏好时合并进来，避免整份旧对象互相覆盖。
try {
  window.addEventListener('storage', e => {
    if (e.key !== key) return
    Object.assign(layout, parseLayout(e.newValue))
  })
} catch { /* optional */ }

export function useLayout() { return layout }
