<template>
  <nav v-if="pages > 1 || total > pageSize" class="pagination" ref="pager" tabindex="-1" :aria-busy="loading" aria-label="分页">
    <span class="pagination-info" role="status">共 {{ total }} 条 · 第 {{ page }} / {{ pages || 1 }} 页</span>
    <div class="pagination-controls">
      <button
        type="button" class="pg-btn"
        :disabled="loading || page <= 1"
        @click="go(1)"
      >首页</button>
      <button
        type="button" class="pg-btn"
        :disabled="loading || page <= 1"
        @click="go(page - 1)"
      >上一页</button>
      <span class="pg-current" aria-current="page">{{ page }}</span>
      <button
        type="button" class="pg-btn"
        :disabled="loading || page >= pages"
        @click="go(page + 1)"
      >下一页</button>
      <button
        type="button" class="pg-btn"
        :disabled="loading || page >= pages"
        @click="go(pages)"
      >末页</button>
    </div>
  </nav>
</template>

<script setup>
import { ref, watch } from 'vue'
// 最小分页控件（原版形态保留）；越界/同页不发 change，避免无谓请求。
const props = defineProps({
  loading: Boolean,
  page: { type: Number, required: true },
  pages: { type: Number, default: 0 },
  pageSize: { type: Number, default: 100 },
  total: { type: Number, default: 0 }
})
const emit = defineEmits(['change'])

// Keep keyboard users at the pager when the active button becomes disabled.
const pager = ref(null)
watch(() => props.loading, busy => {
  if (busy && pager.value?.contains(document.activeElement)) pager.value.focus({ preventScroll: true })
})

function go(n) {
  if (props.loading) return
  const target = Math.max(1, Math.min(props.pages || 1, Math.floor(Number(n)) || 1))
  if (target !== props.page) emit('change', target)
}
</script>

<style scoped>
.pagination {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 14px 18px;
  margin-top: 18px;
  background: var(--bg-card);
  border: 1px solid var(--border);
  border-radius: var(--radius-md, 10px);
  flex-wrap: wrap;
  gap: 12px;
}
.pagination-info { color: var(--text-muted, #64748b); font-size: 13px; }
.pagination-controls { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
.pg-btn {
  background: var(--bg-input, #0f1629);
  border: 1px solid var(--border);
  color: var(--text-primary, #f1f5f9);
  padding: 6px 14px;
  border-radius: var(--radius-sm, 6px);
  cursor: pointer;
  font-size: 13px;
  font-weight: 500;
  transition: all 0.2s cubic-bezier(0.4, 0, 0.2, 1);
}
.pg-btn:hover:not(:disabled) { background: var(--bg-card-hover); border-color: var(--border-light); transform: translateY(-1px); }
.pg-btn:disabled { opacity: 0.45; cursor: not-allowed; }
.pg-current {
  background: var(--primary);
  color: white;
  border-radius: var(--radius-sm, 6px);
  padding: 6px 14px;
  font-size: 13px;
  font-weight: 600;
  box-shadow: 0 0 12px rgba(59, 130, 246, 0.3);
}
</style>
