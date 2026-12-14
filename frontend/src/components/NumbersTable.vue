<script setup>
import { storeToRefs } from 'pinia'

import { useDevicesStore } from '../stores'
import { isNumberAvailable, numberAvailabilityLabel } from '../utils/v511'

const devicesStore = useDevicesStore()
const { filteredNumbers } = storeToRefs(devicesStore)
</script>

<template>
  <div class="numbers-table">
    <div v-if="filteredNumbers.length === 0" class="empty-state compact">
      <div class="empty-icon" aria-hidden="true">
        <svg viewBox="0 0 24 24" fill="currentColor"><path d="M20 4H4c-1.11 0-1.99.89-1.99 2L2 18c0 1.11.89 2 2 2h16c1.11 0 2-.89 2-2V6c0-1.11-.89-2-2-2zm0 14H4v-6h16v6zm0-10H4V6h16v2z"/></svg>
      </div>
      <p>暂无号码数据</p>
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
  opacity: 0.55;
}
</style>
