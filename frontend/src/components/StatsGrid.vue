<template>
  <!-- 只展示真实数字。原版 echarts sparkline 为写死假趋势数据，
       已删（frontend-deploy §1.4/§2.2）；无历史数据源不做真趋势图。 -->
  <div class="stats-grid">
    <div class="stat-card online">
      <div class="stat-icon" aria-hidden="true"><AppIcon name="online" /></div>
      <div class="stat-info">
        <div class="stat-value">{{ online }}</div>
        <div class="stat-label">在线</div>
      </div>
    </div>
    <div class="stat-card offline">
      <div class="stat-icon" aria-hidden="true"><AppIcon name="offline" /></div>
      <div class="stat-info">
        <div class="stat-value">{{ offline }}</div>
        <div class="stat-label">离线</div>
      </div>
    </div>
    <div class="stat-card total">
      <div class="stat-icon" aria-hidden="true">
        <AppIcon name="devices" />
      </div>
      <div class="stat-info">
        <div class="stat-value">{{ total }}</div>
        <div class="stat-label">设备</div>
      </div>
    </div>
    <div class="stat-card sim">
      <div class="stat-icon" aria-hidden="true">
        <AppIcon name="numbers" />
      </div>
      <div class="stat-info">
        <div class="stat-value">{{ simCount }}</div>
        <div class="stat-label">SIM卡</div>
      </div>
    </div>
  </div>
</template>

<script setup>
import AppIcon from './AppIcon.vue'
// 调用方若仍传旧 trend-data，inheritAttrs:false 避免落到根元素上；
// 该 prop 已无意义，Dashboard 侧应删除假趋势数据（集成时对齐）。
defineOptions({ inheritAttrs: false })

defineProps({
  online: { type: Number, default: 0 },
  offline: { type: Number, default: 0 },
  total: { type: Number, default: 0 },
  simCount: { type: Number, default: 0 }
})
</script>

<style scoped>
/* 统计卡样式统一在 app.css（.stats-grid/.stat-card），此处只留布局补充 */
.stat-info { flex: 1; min-width: 0; }
</style>
