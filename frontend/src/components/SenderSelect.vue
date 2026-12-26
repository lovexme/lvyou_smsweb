<template>
  <div class="sender-select" ref="rootRef" @keydown="onKeydown" @focusout="onFocusout">
    <button
      ref="triggerRef" type="button"
      class="select-trigger"
      :disabled="disabled"
      :class="{ open: isOpen }"
      aria-haspopup="listbox"
      :aria-expanded="isOpen"
      :aria-controls="isOpen ? listId : undefined"
      @click="toggle"
    >
      <span class="select-value">{{ selectedLabel || '选择发送卡号' }}</span>
      <span class="select-arrow">{{ isOpen ? '▲' : '▼' }}</span>
    </button>
    <div v-if="isOpen" class="select-dropdown">
      <input
        ref="searchRef"
        v-model="keyword"
        class="form-input sender-search"
        aria-label="搜索发送卡"
        placeholder="搜索号码 / 设备 / IP（服务端搜索）"
        @input="onKeywordInput"
      />
      <div class="sender-list" :id="listId" role="listbox" aria-label="发送卡">
        <div
          class="select-option"
          :class="{ active: !value }"
          role="option" tabindex="-1"
          :aria-selected="!value"
          @click="select(null)"
        >
          选择发送卡号
        </div>
        <div
          v-for="opt in options"
          :key="opt.value"
          class="select-option"
          :class="{ active: value === opt.value }"
          role="option" tabindex="-1"
          :aria-selected="value === opt.value"
          @click="select(opt)"
        >
          {{ opt.label }}
        </div>
      </div>
      <div class="sender-status" aria-live="polite">
        <p v-if="loading" class="sender-hint">搜索中...</p>
        <p v-else-if="error" class="sender-hint sender-error">{{ error }}</p>
        <p v-else-if="loaded && options.length === 0" class="sender-hint">
          无可用发送卡（无卡号码已移出候选，可在号码列表查看）
        </p>
        <p v-if="hiddenUnavailable > 0" class="sender-hint">
          本页已隐藏 {{ hiddenUnavailable }} 个无卡/不可用号码
        </p>
      </div>
        <button
          v-if="hasMore"
          type="button"
          class="sender-more"
          :disabled="loading"
          @click="loadMore"
        >
          加载更多（第 {{ page }} / {{ pages }} 页，共 {{ total }} 个）
        </button>
    </div>
  </div>
</template>

<script setup>
// v5.1.1 发送卡选择器：服务端搜索（号码 API keyword + 分页，输入防抖
// 300ms），不再一次取前 1000 个号码。available=false（无卡）不进
// 发送候选；历史号码仍在号码列表保留展示并打不可用标记。
import { computed, nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'

import { apiErrorText, fetchNumbersPage } from '../api/endpoints'
import { isNumberAvailable } from '../utils/v511'
import { rememberSenderLabel, senderLabelOf } from '../utils/senderLabelCache'
import { registerSessionReset } from '../utils/sessionReset'

const props = defineProps({
  value: { type: String, default: '' },
  disabled: Boolean
})

const emit = defineEmits(['update:value'])

const PAGE_SIZE = 50
const isOpen = ref(false)
const rootRef = ref(null)
const triggerRef = ref(null)
const listId = useId()
const searchRef = ref(null)
const keyword = ref('')
const options = ref([])
const loading = ref(false)
const loaded = ref(false)
const error = ref('')
const page = ref(1)
const pages = ref(0)
const total = ref(0)
const hiddenUnavailable = ref(0)

let _debounce = null
let _seq = 0

// P1-14：会话失效/登出清号码候选缓存与搜索词；在途响应作废。
const _unregisterSessionReset = registerSessionReset(() => {
  _seq++
  if (_debounce) clearTimeout(_debounce)
  isOpen.value = false
  keyword.value = ''
  options.value = []
  loading.value = false
  loaded.value = false
  error.value = ''
  page.value = 1
  pages.value = 0
  total.value = 0
  hiddenUnavailable.value = 0
})
onBeforeUnmount(_unregisterSessionReset)

const hasMore = computed(() => pages.value > page.value)

function optionOf(n) {
  return {
    value: [n.deviceId, n.slot, n.number, n.instance_id].join('|'),
    label:
      n.number + ' (' + (n.operator || '未知') + ' · ' + (n.ip || n.deviceName || '') +
      ' SIM' + n.slot + ')'
  }
}

const selectedLabel = computed(() => {
  if (!props.value) return ''
  const hit = options.value.find(o => o.value === props.value)
  if (hit) return hit.label
  const cached = senderLabelOf(props.value)
  if (cached) return cached
  const [deviceId, slot] = String(props.value).split('|')
  return deviceId && slot ? `设备 #${deviceId} · SIM${slot}` : props.value
})

async function fetchPage(targetPage, append) {
  const seq = ++_seq
  loading.value = true
  error.value = ''
  try {
    const result = await fetchNumbersPage({
      page: targetPage,
      pageSize: PAGE_SIZE,
      keyword: keyword.value.trim()
    })
    if (seq !== _seq) return
    const available = []
    let hidden = 0
    for (const n of result.items) {
      if (isNumberAvailable(n)) available.push(optionOf(n))
      else hidden++
    }
    available.forEach(o => rememberSenderLabel(o.value, o.label))
    options.value = append ? [...options.value, ...available] : available
    hiddenUnavailable.value = append ? hiddenUnavailable.value + hidden : hidden
    page.value = result.page
    pages.value = result.pages
    total.value = result.total
    loaded.value = true
  } catch (e) {
    if (seq !== _seq) return
    // 搜索失败与「无号码」分开提示，不冒充空候选。
    error.value = apiErrorText(e, '发送卡搜索失败，请重试')
  } finally {
    if (seq === _seq) loading.value = false
  }
}

function resetChoices() {
  _seq++
  clearTimeout(_debounce)
  _debounce = null
  options.value = []
  loading.value = false
  loaded.value = false
  error.value = ''
  page.value = 1
  pages.value = 0
  total.value = 0
  hiddenUnavailable.value = 0
}

function onKeywordInput() {
  resetChoices()
  loading.value = true
  _debounce = setTimeout(() => {
    _debounce = null
    if (isOpen.value) fetchPage(1, false)
  }, 300)
}

function loadMore() {
  if (!isOpen.value || !loaded.value || loading.value || !hasMore.value) return
  fetchPage(page.value + 1, true)
}

function close(restore = false) {
  if (!isOpen.value) return
  isOpen.value = false
  resetChoices()
  if (restore) triggerRef.value?.focus()
}

async function toggle() {
  if (props.disabled) return
  if (isOpen.value) return close(true)
  isOpen.value = true
  resetChoices()
  fetchPage(1, false)
  await nextTick()
  if (isOpen.value) searchRef.value?.focus()
}

function onKeydown(e) {
  if (props.disabled || e.isComposing || e.keyCode === 229) return
  if (!isOpen.value) {
    if (e.target === triggerRef.value && ['ArrowUp', 'ArrowDown'].includes(e.key)) {
      e.preventDefault()
      toggle()
    }
    return
  }
  if (e.key === 'Escape') {
    e.preventDefault()
    e.stopPropagation()
    close(true)
    return
  }
  const choices = [...(rootRef.value?.querySelectorAll('[role="option"]') || [])]
  const idx = choices.indexOf(e.target)
  if (idx < 0 && e.target !== searchRef.value) return
  switch (e.key) {
    case 'ArrowDown':
      e.preventDefault()
      choices[Math.min(idx + 1, choices.length - 1)]?.focus()
      break
    case 'ArrowUp':
      e.preventDefault()
      if (idx === 0) searchRef.value?.focus()
      else choices[idx < 0 ? choices.length - 1 : idx - 1]?.focus()
      break
    case 'Home':
    case 'End':
      if (idx < 0) break // keep native caret navigation in search
      e.preventDefault()
      choices[e.key === 'Home' ? 0 : choices.length - 1]?.focus()
      break
    case 'Enter':
    case ' ':
      if (idx < 0) break
      e.preventDefault()
      e.stopPropagation()
      select(idx === 0 ? null : options.value[idx - 1])
      break
  }
}

function onFocusout(e) {
  if (e.relatedTarget && !rootRef.value?.contains(e.relatedTarget)) close()
}

watch(() => props.disabled, disabled => { if (disabled) close() })


function select(opt) {
  if (props.disabled) return
  if (opt) rememberSenderLabel(opt.value, opt.label)
  emit('update:value', opt ? opt.value : '')
  close(true)
}

function handleClickOutside(e) {
  if (isOpen.value && rootRef.value && !rootRef.value.contains(e.target)) {
    close()
  }
}

onMounted(() => document.addEventListener('click', handleClickOutside))
onBeforeUnmount(() => {
  document.removeEventListener('click', handleClickOutside)
  if (_debounce) clearTimeout(_debounce)
  _seq++
})
</script>

<style scoped>
.sender-select {
  position: relative;
  width: 100%;
}
.select-trigger {
  display: flex;
  align-items: center;
  justify-content: space-between;
  width: 100%;
  background: var(--bg-input, #0f1629);
  border: 1px solid var(--border, #1e293b);
  border-radius: var(--radius-md, 10px);
  padding: 12px 14px;
  cursor: pointer;
  font-size: 14px;
  color: var(--text-primary, #f1f5f9);
  text-align: left;
}
.select-trigger.open {
  border-color: var(--primary, #3b82f6);
  box-shadow: 0 0 0 3px var(--primary-glow, rgba(59, 130, 246, 0.25));
}
.select-value {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.select-arrow {
  font-size: 10px;
  color: var(--text-muted, #64748b);
  margin-left: 8px;
  flex-shrink: 0;
}
.select-dropdown {
  position: absolute;
  top: calc(100% + 6px);
  left: 0;
  right: 0;
  background: var(--bg-card, #1a2035);
  border: 1px solid var(--border, #1e293b);
  border-radius: var(--radius-md, 10px);
  z-index: 100;
  box-shadow: 0 8px 32px rgba(0, 0, 0, 0.5);
  padding: 8px;
}
.sender-search {
  width: 100%;
  margin-bottom: 6px;
}
.sender-list {
  max-height: 260px;
  overflow-y: auto;
}
.select-option {
  padding: 10px 14px;
  cursor: pointer;
  font-size: 14px;
  color: var(--text-primary, #f1f5f9);
  border-radius: 6px;
}
.select-option:focus-visible { outline: 2px solid var(--primary, #3b82f6); outline-offset: -2px; }
.select-option:hover {
  background: var(--bg-card-hover, #243050);
}
.select-option.active {
  background: var(--action);
  color: var(--on-primary);
}
.sender-hint {
  margin: 6px 10px;
  font-size: 12px;
  color: var(--text-muted, #64748b);
}
.sender-error {
  color: var(--danger, #ef4444);
}
.sender-more {
  width: 100%;
  padding: 9px;
  background: none;
  border: 1px dashed var(--border, #1e293b);
  border-radius: 6px;
  color: var(--text-muted, #64748b);
  cursor: pointer;
  font-size: 13px;
}
.sender-more:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
</style>
