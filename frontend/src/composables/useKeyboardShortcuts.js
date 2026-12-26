import { onMounted, onBeforeUnmount } from 'vue'

// F3：快捷键不吞输入。统一过滤（frontend-deploy §2.3 F3）：
// - 目标为 input/textarea/select/contenteditable：放行不拦截
//   （唯一例外 Ctrl+K：本就是组合键，只聚焦搜索框，输入中也可达）
// - 弹窗打开中（.modal-overlay 存在）：全部放行，Esc 归弹窗自己
// - IME 组合中（isComposing / keyCode 229）：放行，选词空格不被吞
// - e.repeat（长按连发）、Alt/Shift 组合：放行
// - Ctrl/Meta 组合只匹配显式声明 ctrl 的快捷键
// - Delete 快捷键已去掉：即使调用方仍声明也永不触发（批量删除走按钮）
const EDITABLE_SELECTOR = 'input, textarea, select, [contenteditable]:not([contenteditable="false"])'

export function isEditableTarget(target) {
  if (!target || typeof target.closest !== 'function') return false
  if (target.isContentEditable) return true
  return Boolean(target.closest(EDITABLE_SELECTOR))
}

function normalizeKey(key) {
  if (key === ' ') return 'space'
  const k = String(key || '').toLowerCase()
  if (k === 'escape') return 'esc'
  return k
}

export function useKeyboardShortcuts(shortcuts) {
  function handleKeydown(e) {
    // Nested controls (e.g. sender listbox) may have already handled Space.
    if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return
    if (e.repeat) return
    if (e.altKey || e.shiftKey) return
    if (typeof document !== 'undefined' && document.querySelector('.modal-overlay, dialog[open]')) return

    const key = normalizeKey(e.key)
    const ctrl = Boolean(e.ctrlKey || e.metaKey)
    const editable = isEditableTarget(e.target)

    for (const [combo, handler] of Object.entries(shortcuts || {})) {
      const parts = combo.toLowerCase().split('+').map(p => p.trim())
      const needCtrl = parts.includes('ctrl') || parts.includes('meta')
      const needKey = normalizeKey(parts[parts.length - 1])

      // Delete 已去掉（§2.3 F3 默认）：声明了也不触发
      if (needKey === 'delete' || needKey === 'del') continue
      if (needCtrl !== ctrl || key !== needKey) continue
      // 可编辑元素内只放行 Ctrl+K，其余一律不拦截
      if (editable && !(needCtrl && needKey === 'k')) return
      // Space 落在按钮/链接上时浏览器会激活该控件，再触发快捷键会双动作
      if (needKey === 'space' && e.target && typeof e.target.closest === 'function' &&
          e.target.closest('button, a, summary, [role="button"], [role="option"], [role="listbox"], label')) {
        return
      }
      e.preventDefault()
      handler(e)
      break
    }
  }

  onMounted(() => window.addEventListener('keydown', handleKeydown))
  onBeforeUnmount(() => window.removeEventListener('keydown', handleKeydown))
  return { handleKeydown }
}
