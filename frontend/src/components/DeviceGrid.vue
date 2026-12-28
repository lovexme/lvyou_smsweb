<script setup>
import AppIcon from './AppIcon.vue'
import { computed, ref } from 'vue'
import { storeToRefs } from 'pinia'
import { useDevicesStore, useScanStore } from '../stores'
import { useDeviceActions } from '../composables/useDeviceActions'
import { useDetail } from '../composables/useDetail'
import { displayName, prettyTime } from '../utils/format'

const props = defineProps({
  devices: { type: Array, default: () => [] },
  selectedIds: { type: Array, default: () => [] },
  // 筛选无结果时调用方应传「无符合筛选的设备」类文案，
  // 避免一律提示扫描（误导）。缺省保持原版空状态。
  emptyText: { type: String, default: '暂无设备，请先扫描' },
  showEmptyScan: { type: Boolean, default: true },
  // default | online | signal | name
  sortMode: { type: String, default: 'default' },
  // card | list：列表模式只压缩卡片排版，操作与展开不变
  view: { type: String, default: 'card' }
})

const emit = defineEmits(['toggle-select', 'show-detail', 'rename', 'set-group', 'delete'])

const { scanning } = storeToRefs(useScanStore())
const { startScanAdd, pingOne, restartOne, slotRestartOne, restartBusy } = useDeviceActions()
const { showDetail } = useDetail()

const expanded = ref(null)

// v5.9.9：设备置顶（本地保存）+ 排序。置顶项恒排最前，其余按所选排序方式。
const PIN_KEY = 'lvyou.pinnedDevices'
function readPinned() {
  try {
    const raw = JSON.parse(localStorage.getItem(PIN_KEY) || '[]')
    return Array.isArray(raw) ? raw : []
  } catch { return [] }
}
const pinnedIds = ref(readPinned())
function isPinned(d) { return pinnedIds.value.includes(d.id) }
function togglePin(d) {
  pinnedIds.value = isPinned(d) ? pinnedIds.value.filter(id => id !== d.id) : [...pinnedIds.value, d.id]
  try { localStorage.setItem(PIN_KEY, JSON.stringify(pinnedIds.value)) } catch { /* 隐私模式忽略 */ }
}
function maxSignal(d) {
  const a = Number(d.sims?.sim1?.signal) || 0
  const b = Number(d.sims?.sim2?.signal) || 0
  return Math.max(a, b)
}
const sortedDevices = computed(() => {
  const list = [...props.devices]
  const mode = props.sortMode
  if (mode === 'name') list.sort((a, b) => displayName(a).localeCompare(displayName(b), 'zh-Hans-CN'))
  else if (mode === 'signal') list.sort((a, b) => maxSignal(b) - maxSignal(a))
  else if (mode === 'online') list.sort((a, b) => Number(b.status === 'online') - Number(a.status === 'online'))
  return [...list.filter(isPinned), ...list.filter(d => !isPinned(d))]
})
const dragDevice = ref(null)
const dragOverId = ref(null)

function sourceLabel(d) {
  const m = { heartbeat: ' · 心跳', probe: ' · 探活', scan: ' · 扫描', identity_conflict: ' · 身份冲突（请重新扫描）' }
  return m[d.lastSeenSource] || ''
}
function lastSeenTitle(d) {
  const src = { heartbeat: '推送心跳', probe: '主动探活', scan: '扫描发现', identity_conflict: '设备身份冲突（请重新扫描）' }[d.lastSeenSource] || '未知来源'
  const hb = Number(d.lastHeartbeatTs) ? `；最后心跳 ${new Date(Number(d.lastHeartbeatTs) * 1000).toLocaleString('zh-CN', { hour12: false })}` : ''
  return `在线来源：${src}${hb}`
}
function isSelected(id) {
  return props.selectedIds.includes(id)
}

function handleDragStart(e, device) {
  dragDevice.value = device
  e.dataTransfer.effectAllowed = 'move'
  e.target.classList.add('dragging')
}

function handleDragEnd(e) {
  e.target.classList.remove('dragging')
  dragDevice.value = null
  dragOverId.value = null
}

function handleDragOver(e, device) {
  e.preventDefault()
  e.dataTransfer.dropEffect = 'move'
  if (dragDevice.value && dragDevice.value.id !== device.id) {
    dragOverId.value = device.id
  }
}

function handleDragLeave() {
  dragOverId.value = null
}

function handleDrop(e, targetDevice) {
  e.preventDefault()
  if (dragDevice.value && dragDevice.value.id !== targetDevice.id) {
    emit('set-group', dragDevice.value, targetDevice.grp || 'auto')
  }
  dragOverId.value = null
}
</script>

<template>
  <div class="cards-grid" :class="{ 'view-list': view === 'list' }">
    <div v-if="devices.length === 0" class="empty-state">
      <div class="empty-icon" aria-hidden="true">
        <AppIcon name="devices" />
      </div>
      <p>{{ emptyText }}</p>
      <button v-if="showEmptyScan" type="button" class="empty-btn" @click="startScanAdd" :disabled="scanning">
        {{ scanning ? '扫描中...' : '开始扫描' }}
      </button>
    </div>

    <div
      v-for="d in sortedDevices"
      :key="d.id"
      class="device-card"
      :class="{
        selected: isSelected(d.id),
        offline: d.status !== 'online',
        'drag-over': dragOverId === d.id
      }"
      draggable="true"
      @dragstart="handleDragStart($event, d)"
      @dragend="handleDragEnd"
      @dragover="handleDragOver($event, d)"
      @dragleave="handleDragLeave"
      @drop="handleDrop($event, d)"
    >
      <div class="card-header">
        <button
          type="button"
          class="card-checkbox"
          :aria-pressed="isSelected(d.id)"
          :aria-label="`选择设备 ${d.ip || d.id}`"
          @click="emit('toggle-select', d.id)"
        >
          <span :class="['checkbox', { checked: isSelected(d.id) }]">{{ isSelected(d.id) ? '✓' : '' }}</span>
        </button>
        <div class="card-status" :class="d.status">
          {{ d.status === 'online' ? '在线' : '离线' }}
        </div>
        <div v-if="isPinned(d)" class="card-status pinned" title="已置顶，排序时始终在最前">置顶</div>
        <div v-if="d.identity_conflict" class="card-status identity-unconfirmed" title="设备返回的硬件身份与登记不符，请重新扫描核对">
          身份冲突
        </div>
        <div v-else-if="d.identityUnconfirmed" class="card-status identity-unconfirmed" title="扫描无身份佐证，旧预览已失效，请核对设备后重新预览">
          身份未确认
        </div>
      </div>

      <div class="card-body">
        <div class="device-name">{{ displayName(d) }}</div>
        <div class="device-ip">{{ d.ip }}</div>
        <div class="device-mac">{{ d.mac || '-' }}</div>

        <div
          v-if="(d.sims && d.sims.sim1 && (d.sims.sim1.number || d.sims.sim1.operator)) || (d.sims && d.sims.sim2 && (d.sims.sim2.number || d.sims.sim2.operator))"
          class="sims-info"
        >
          <div v-if="d.sims && d.sims.sim1 && (d.sims.sim1.number || d.sims.sim1.operator)" class="sim-item">
            <span class="sim-label">SIM1</span>
            <span class="sim-op">{{ d.sims.sim1.operator || '-' }}</span>
            <span class="sim-signal" v-if="d.sims.sim1.signal > 0">{{ d.sims.sim1.signal }}%</span>
            <span class="sim-num">{{ d.sims.sim1.number || '-' }}</span>
          </div>
          <div v-if="d.sims && d.sims.sim2 && (d.sims.sim2.number || d.sims.sim2.operator)" class="sim-item">
            <span class="sim-label">SIM2</span>
            <span class="sim-op">{{ d.sims.sim2.operator || '-' }}</span>
            <span class="sim-signal" v-if="d.sims.sim2.signal > 0">{{ d.sims.sim2.signal }}%</span>
            <span class="sim-num">{{ d.sims.sim2.number || '-' }}</span>
          </div>
        </div>

        <div class="device-meta">
          <span class="device-group">{{ d.grp || 'auto' }}</span>
          <span class="device-time" :title="lastSeenTitle(d)">{{ prettyTime(d.lastSeen) }}{{ sourceLabel(d) }}</span>
        </div>
      </div>

      <div class="card-actions">
        <button class="card-btn" @click="showDetail(d)" title="详情" aria-label="详情">
          <AppIcon name="detail" />
        </button>
        <button class="card-btn" @click="emit('rename', d)" title="改名" aria-label="改名">
          <AppIcon name="edit" />
        </button>
        <button class="card-btn" @click="emit('set-group', d)" title="分组" aria-label="分组">
          <AppIcon name="group" />
        </button>
        <button type="button" class="card-btn" :aria-expanded="expanded === d.id"
          :aria-label="'更多操作 ' + displayName(d)" @click="expanded = expanded === d.id ? null : d.id">更多</button>
      </div>

      <div v-if="expanded === d.id" class="card-ops">
        <button type="button" class="card-op-btn" :aria-pressed="isPinned(d)" @click="togglePin(d)" :title="isPinned(d) ? '取消置顶' : '置顶该设备（本地保存）'">{{ isPinned(d) ? '取消置顶' : '置顶' }}</button>
        <button class="card-op-btn" @click="pingOne(d)" title="探活（成功刷新在线状态）">探活</button>
        <button class="card-op-btn danger" :disabled="restartBusy" @click="restartOne(d)" title="重启整机（需确认）">重启</button>
        <button type="button" class="card-op-btn danger" :disabled="restartBusy" @click="slotRestartOne(d, 1)" title="重启 SIM1 卡槽（需确认）">卡1重启</button>
        <button type="button" class="card-op-btn danger" :disabled="restartBusy" @click="slotRestartOne(d, 2)" title="重启 SIM2 卡槽（需确认）">卡2重启</button>
        <button class="card-op-btn danger" @click="emit('delete', d)">删除</button>
      </div>

      <div class="drag-hint" v-if="dragOverId === d.id">
        拖放到此处分组
      </div>
    </div>
  </div>
</template>

<style scoped>
.card-checkbox { background: none; border: none; padding: 2px; cursor: pointer; }
/* v5.9.9 列表模式：卡片压成单行，展开的更多操作仍占整行 */
.cards-grid.view-list { display: flex; flex-direction: column; gap: 8px; }
.cards-grid.view-list .device-card { display: flex; align-items: center; flex-wrap: wrap; gap: 10px; padding: 8px 12px; cursor: default; }
.cards-grid.view-list .device-card:active { cursor: default; }
.cards-grid.view-list .card-header { flex: 0 0 auto; }
.cards-grid.view-list .card-body { display: flex; align-items: center; flex: 1 1 360px; min-width: 0; flex-wrap: wrap; gap: 2px 14px; padding: 0; }
.cards-grid.view-list .device-mac { display: none; }
.cards-grid.view-list .sims-info { display: flex; flex-wrap: wrap; gap: 4px 12px; margin: 0; }
.cards-grid.view-list .card-actions { flex: 0 0 auto; border-top: none; padding: 0; }
.cards-grid.view-list .card-actions .card-btn { white-space: nowrap; }
.cards-grid.view-list .card-ops { flex: 1 1 100%; }
@media (max-width: 640px) {
  .cards-grid.view-list .card-body { flex-basis: 100%; }
}
.device-card {
  position: relative;
  cursor: grab;
}
.device-card:active { cursor: grabbing; }
.device-card.dragging { opacity: 0.5; transform: scale(0.95); }
.device-card.drag-over {
  border-color: var(--primary);
  box-shadow: 0 0 0 2px var(--primary-glow);
}
.card-status.pinned { color: var(--primary); border-color: var(--primary); }
.card-ops {
  display: flex; flex-wrap: wrap;
  border-top: 1px solid var(--border);
}
.card-op-btn {
  flex: 1 0 58px; min-height: 38px;
  background: none;
  border: none;
  border-right: 1px solid var(--border);
  color: var(--text-muted);
  padding: 8px 2px;
  font-size: 12px;
  cursor: pointer;
  transition: all 0.2s;
}
.card-op-btn:last-child { border-right: none; }
.card-op-btn:hover:not(:disabled) {
  color: var(--primary);
  background: var(--bg-card-hover);
}
.card-op-btn.danger:hover:not(:disabled) { color: var(--danger); }
.card-op-btn:disabled { opacity: 0.4; cursor: not-allowed; }
.drag-hint {
  position: absolute;
  inset: 0;
  background: rgba(59, 130, 246, 0.1);
  border: 2px dashed var(--primary);
  border-radius: var(--radius-lg);
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: 14px;
  font-weight: 600;
  color: var(--primary);
  pointer-events: none;
  z-index: 10;
}
</style>
