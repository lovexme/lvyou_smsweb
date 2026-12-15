import { reactive, watch } from 'vue'
import { parseLayout } from '../utils/layout'

const key = 'lvyou.layout.v1'
let saved
try { saved = localStorage.getItem(key) } catch { /* optional */ }

// Only UI preferences persist. Never save selections, numbers or drafts here.
const layout = reactive(parseLayout(saved))
watch(layout, value => {
  try { localStorage.setItem(key, JSON.stringify(value)) } catch { /* session only */ }
})
export function useLayout() { return layout }
