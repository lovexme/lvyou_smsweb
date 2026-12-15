<script setup>
import { useLayout } from '../composables/useLayout'
import { modes, densities } from '../utils/layout'
defineProps({ density: Boolean })
const layout = useLayout()
</script>
<template>
  <div class="layout-picker" role="group" :aria-label="density ? '卡片密度' : '页面布局'">
    <button v-for="(label, id) in (density ? densities : modes)" :key="id" type="button"
      :aria-pressed="(density ? layout.density : layout.mode) === id"
      @click="density ? layout.density = id : layout.mode = id">{{ label }}</button>
  </div>
</template>
