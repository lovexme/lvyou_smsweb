<template>
  <button v-if="failedIds.length" type="button" class="btn-secondary btn-sm btn-retry-failed"
    @click="emit('retry', failedIds)">
    重选失败项（{{ failedIds.length }} 台）
  </button>
</template>

<script setup>
import { computed } from 'vue'

const props = defineProps({ results: { type: Array, default: () => [] } })
const emit = defineEmits(['retry'])
// ok === false 才算失败；未确认项（unconfirmed）也计入，因为需要人工复核后重试。
const failedIds = computed(() =>
  props.results.filter(r => r && r.ok === false).map(r => r.id).filter(id => Number.isSafeInteger(id)))
</script>
