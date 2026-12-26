<template>
  <div class="page-shell">
    <AppHeader
      :loading="devicesStore.loading"
      :scanning="scanning"
      :cancelling="scanStore.cancelling"
      :scan-status="scanStore.scanStatus"
      :is-dark="isDark"
      @scan="startScanAdd"
      @cancel-scan="cancelScanAdd"
      @refresh="refresh"
      @logout="handleLogout"
      @toggle-theme="toggleTheme"
      @open-settings="$router.push('/settings')"
    />

    <div class="toolbar">
      <div class="toolbar-left">
        <input v-model="searchText" class="search-input" aria-label="搜索号码" placeholder="搜索号码/设备/IP..." />
        <select v-model="groupFilter" class="filter-select" aria-label="分组筛选">
          <option value="all">全部分组</option>
          <option v-for="g in uniqueGroups.filter(x => x !== 'all')" :key="g" :value="g">{{ g }}</option>
        </select>
      </div>
    </div>

    <div class="tab-bar">
      <button type="button" class="tab-btn" @click="$router.push('/dashboard')">
        设备列表 ({{ devicesStore.devicesTotal }})
      </button>
      <button type="button" class="tab-btn active" aria-current="page">
        号码列表 ({{ devicesStore.numbersTotal }})
      </button>
    </div>

    <p v-if="devicesStore.numbersStale" class="numbers-stale" role="status">
      {{ devicesStore.numbersUpdatedAt
        ? '暂时无法获取号码状态，显示上次结果（' + new Date(devicesStore.numbersUpdatedAt).toLocaleTimeString() + '）。'
        : '暂时无法获取号码状态，请稍后刷新。' }}
    </p>
    <NumbersTable />

    <!-- 单分页：NumbersTable 内已删分页器（修原版双分页，F-20） -->
    <Pagination
      :loading="devicesStore.loading"
      :page="devicesStore.numbersPage"
      :pages="devicesStore.numbersPages"
      :page-size="devicesStore.numbersPageSize"
      :total="devicesStore.numbersTotal"
      @change="devicesStore.setNumbersPage"
    />
  </div>
</template>

<script setup>
import { startVisiblePoll } from '../utils/inbox54'
import { onMounted, onUnmounted } from 'vue'
import { useRouter } from 'vue-router'
import { storeToRefs } from 'pinia'
import { useAuthStore, useDevicesStore, useNoticeStore, useScanStore } from '../stores'
import AppHeader from '../components/AppHeader.vue'
import NumbersTable from '../components/NumbersTable.vue'
import Pagination from '../components/Pagination.vue'
import { useDeviceActions } from '../composables/useDeviceActions'
import { useTheme } from '../composables/useTheme'

const router = useRouter()
const authStore = useAuthStore()
const devicesStore = useDevicesStore()
const scanStore = useScanStore()

const { searchText, groupFilter, uniqueGroups } = storeToRefs(devicesStore)
const { scanning } = storeToRefs(scanStore)

const { refresh, startScanAdd, cancelScanAdd } = useDeviceActions()
const { isDark, toggleTheme } = useTheme()

async function handleLogout() {
  await authStore.logout(true)
  router.push('/login')
}

let stopPoll
const visible = () => !!stopPoll && !document.hidden && authStore.authed && router.currentRoute.value.path === '/numbers'
onUnmounted(() => { stopPoll?.(); stopPoll = null })

onMounted(async () => {
  stopPoll = startVisiblePoll(() => devicesStore.refreshNumberStatus(visible), 45000)
  // 直达号码页必须拉数据（修原版只 restore 不 refresh、直达为空，F-20）。
  // 搜索/分页参数由 devices store 统一带 q/group/page/page_size 对齐后端。
  const ok = await authStore.restore()
  if (!stopPoll) return
  if (ok) {
    void scanStore.restore()
    await devicesStore.refresh()
  } else if (authStore.status === 'guest') {
    router.push('/login')
  } else {
    useNoticeStore().set('无法确认登录状态（网络异常），请检查服务后刷新', 'warn')
    await devicesStore.refresh()
  }
})
</script>

<style scoped>
.numbers-stale { margin: 0 0 12px; font-size: .9rem; }
</style>
