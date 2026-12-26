// Native dialogs and ConfirmModal manage their own keyboard focus.
const stack = []
const bindings = new WeakMap()
const controls = 'button, input, select, textarea, a[href], [tabindex], summary'

export const modalFocus = {
  mounted(el) {
    const opener = document.activeElement
    stack.push(el)
    el.tabIndex = -1
    const active = () => stack.at(-1) === el && !document.querySelector('dialog[open], [role="alertdialog"]')
    function keydown(event) {
      if (!active() || event.defaultPrevented || event.isComposing) return
      if (event.key === 'Escape') {
        if (el.querySelector('[aria-expanded="true"][aria-haspopup]')) return
        event.preventDefault()
        event.stopPropagation()
        // Respect busy guards and the component's own close handler.
        el.querySelector('.modal-close:not(:disabled)')?.click()
        return
      }
      if (event.key !== 'Tab') return
      const choices = [...el.querySelectorAll(controls)].filter(node =>
        node.tabIndex >= 0 && !node.matches(':disabled') && node.getClientRects().length &&
        getComputedStyle(node).visibility !== 'hidden')
      const index = choices.indexOf(document.activeElement)
      if (index < 0 || index === (event.shiftKey ? 0 : choices.length - 1)) {
        event.preventDefault()
        const target = event.shiftKey ? choices.at(-1) : choices[0]
        ;(target || el).focus()
      }
    }
    bindings.set(el, { opener, keydown })
    window.addEventListener('keydown', keydown, true)
    if (active() && !el.contains(document.activeElement)) el.focus({ preventScroll: true })
  },
  unmounted(el) {
    const { opener, keydown } = bindings.get(el)
    window.removeEventListener('keydown', keydown, true)
    stack.splice(stack.indexOf(el), 1)
    bindings.delete(el)
    if (opener?.isConnected && document.activeElement === document.body &&
        (!stack.length || stack.at(-1).contains(opener))) opener.focus({ preventScroll: true })
  }
}
