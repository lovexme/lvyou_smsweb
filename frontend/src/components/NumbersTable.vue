<script setup>
import AppIcon from './AppIcon.vue'
import { storeToRefs } from 'pinia'

import { useDevicesStore } from '../stores'
import { isNumberAvailable, numberAvailabilityLabel } from '../utils/v511'

const devicesStore = useDevicesStore()
const { filteredNumbers } = storeToRefs(devicesStore)
</script>

<template>
  <div v-if="filteredNumbers.length || !devicesStore.numbersStale" class="numbers-table" role="region" aria-label="号码列表" :tabindex="filteredNumbers.length ? 0 : undefined">
    <p v-if="!filteredNumbers.length && devicesStore.loading" class="empty-state compact" role="status">加载中…</p>
    <div v-else-if="filteredNumbers.length === 0" class="empty-state compact" role="status">
      <div class="empty-icon" aria-hidden="true">
        <AppIcon name="numbers" />
      </div>
      <p>{{ devicesStore.searchText || devicesStore.groupFilter !== 'all' ? '无符合筛选的号码' : '暂无号码数据' }}</p>
    </div>
    <table v-else>
      <thead>
        <tr>
          <th scope="col">号码</th><th scope="col">运营商</th><th scope="col">设备</th><th scope="col">IP</th><th scope="col">分组</th><th scope="col">槽位</th><th scope="col">状态</th>
        </tr>
      </thead>
      <tbody>
        <!-- 无卡（available=false）历史号码保留展示并打不可用标记，
             仅移出发送候选（复核 05）。 -->
        <tr
          v-for="n in filteredNumbers"
          :key="String(n.deviceId) + '-' + String(n.slot)"
          :class="{ 'number-unavailable': !isNumberAvailable(n) }"
        >
          <td class="mono">{{ n.number }}</td>
          <td>{{ n.operator || '-' }}</td>
          <td>{{ n.alias || n.deviceName }}</td>
          <td class="mono">{{ n.ip }}</td>
          <td>{{ n.grp || 'auto' }}</td>
          <td>SIM{{ n.slot }}</td>
          <td>
            <span :class="['status-badge', isNumberAvailable(n) ? 'online' : 'warn']">
              {{ numberAvailabilityLabel(n) }}
            </span>
          </td>
        </tr>
      </tbody>
    </table>
    <!-- 分页器只在 NumbersView 渲染一处（修原版双分页，F-20） -->
  </div>
</template>

<style scoped>
.number-unavailable {
  color: var(--text-secondary);
}
</style>
