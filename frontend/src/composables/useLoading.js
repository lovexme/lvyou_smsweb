import { ref } from 'vue'

import { registerSessionReset } from '../utils/sessionReset'

// Shared "something is in flight" spinner flag used by every modal and toolbar
// button. A module-level singleton so App.vue and the workflow composables
// (messaging / wifi / ota / config / detail) all drive the same global ref.
const loading = ref(false)

// P1-14：会话失效时全局 loading 复位，避免重登后假忙碌。
registerSessionReset(() => {
  loading.value = false
})

export function useLoading() {
  return loading
}
