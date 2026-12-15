<script setup>
import { useLayout } from '../composables/useLayout'
import { ref } from 'vue'
import { storeToRefs } from 'pinia'
import { useDevicesStore, useScanStore } from '../stores'
import { useDeviceActions } from '../composables/useDeviceActions'
import { useDetail } from '../composables/useDetail'
import { displayName, prettyTime } from '../utils/format'

const layout = useLayout()
const props = defineProps({
  devices: { type: Array, default: () => [] },
  selectedIds: { type: Array, default: () => [] },
  // 筛选无结果时调用方应传「无符合筛选的设备」类文案，
  // 避免一律提示扫描（误导）。缺省保持原版空状态。
  emptyText: { type: String, default: '暂无设备，请先扫描' },
  showEmptyScan: { type: Boolean, default: true }
})

const emit = defineEmits(['ota-one', 'compose', 'toggle-select', 'show-detail', 'rename', 'set-group', 'delete'])

const { scanning } = storeToRefs(useScanStore())
const { startScanAdd, pingOne, restartOne, slotRestartOne, restartBusy } = useDeviceActions()
const { showDetail } = useDetail()

const expandedId = ref(null)
const dragDevice = ref(null)
const dragOverId = ref(null)

function simStatusText(sim) {
  const st = (sim?.status || '').toLowerCase()
  if (!st || st === 'nosim' || st === 'no_sim' || st === 'absent') return '无卡'
  if (st.includes('pin')) return 'PIN 锁定'
  if (st.includes('search') || st.includes('register')) return '搜网中'
  return sim.status
}
function sourceLabel(d) {
  const m = { heartbeat: ' · 心跳', probe: ' · 探活', scan: ' · 扫描' }
  return m[d.lastSeenSource] || ''
}
function lastSeenTitle(d) {
  const src = { heartbeat: '推送心跳', probe: '主动探活', scan: '扫描发现' }[d.lastSeenSource] || '未知来源'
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
  <div class="cards-grid" :class="layout.density">
    <div v-if="devices.length === 0" class="empty-state">
      <div class="empty-icon" aria-hidden="true">
        <svg viewBox="0 0 24 24" fill="currentColor"><path d="M4 6h18V4H4c-1.1 0-2 .9-2 2v11H0v3h14v-3H4V6z"/></svg>
      </div>
      <p>{{ emptyText }}</p>
      <button v-if="showEmptyScan" type="button" class="empty-btn" @click="startScanAdd" :disabled="scanning">
        {{ scanning ? '扫描中...' : '开始扫描' }}
      </button>
    </div>

    <div
      v-for="d in devices"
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
        <button v-if="layout.mode==='modern'" class="device-name" :title="displayName(d)" @click="showDetail(d)">{{ displayName(d) }}</button>
        <div class="card-status" :class="d.status">
          {{ d.status === 'online' ? '在线' : '离线' }}
        </div>
        <div v-if="d.identityUnconfirmed" class="card-status identity-unconfirmed" title="扫描无身份佐证，旧预览已失效，请核对设备后重新预览">
          身份未确认
        </div>
      </div>

      <div class="card-body">
        <div v-if="layout.mode!=='modern'" class="device-name">{{ displayName(d) }}</div>
        <div class="device-ip">{{ d.ip }}</div>
        <div class="device-mac">{{ d.mac || '-' }}</div>

        <div v-if="layout.density === 'detailed'" class="extra-info">
          <div>{{ d.model || '型号未知' }} · 固件 {{ d.firmware || '—' }}</div>
          <div>WiFi {{ d.currentWifi || '—' }}</div>
        </div>
        <div class="sims-info" v-if="d.sims">
          <template v-for="slot in [1, 2]" :key="slot">
            <div v-if="d.sims['sim'+slot]" class="sim-item">
              <span class="sim-label">SIM{{ slot }}</span>
              <span class="sim-num">{{ d.sims['sim'+slot].number || simStatusText(d.sims['sim'+slot]) }}</span>
              <span v-if="d.sims['sim'+slot].number" class="sim-op">{{ d.sims['sim'+slot].operator || '—' }}</span>
              <span v-if="d.sims['sim'+slot].signal > 0" class="sim-signal">{{ d.sims['sim'+slot].signal }}%</span>
              <span v-if="d.status === 'online' && d.sims['sim'+slot].available && d.sims['sim'+slot].number" class="sim-quick">
                <button type="button" :aria-label="`用 ${d.ip} SIM${slot} ${d.sims['sim'+slot].number} 发短信`" @click="emit('compose', d, slot, 'sms')">短信</button>
                <button type="button" :aria-label="`用 ${d.ip} SIM${slot} ${d.sims['sim'+slot].number} 拨号`" @click="emit('compose', d, slot, 'dial')">拨号</button>
              </span>
            </div>
          </template>
        </div>
        <div class="device-meta">
          <span class="device-group">{{ d.grp || 'auto' }}</span>
          <span class="device-time" :title="lastSeenTitle(d)">{{ prettyTime(d.lastSeen) }}{{ sourceLabel(d) }}</span>
        </div>
      </div>

      <div class="card-actions" :class="{expanded: expandedId===d.id}">
        <button class="card-btn" @click="showDetail(d)" title="详情" aria-label="详情">
          <svg viewBox="0 0 20 20" fill="currentColor"><path d="M10 12a2 2 0 100-4 2 2 0 000 4z"/><path fill-rule="evenodd" d="M.458 10C1.732 5.943 5.522 3 10 3s8.268 2.943 9.542 7c-1.274 4.057-5.064 7-9.542 7S1.732 14.057.458 10zM14 10a4 4 0 11-8 0 4 4 0 018 0z" clip-rule="evenodd"/></svg>
          <span v-if="layout.mode==='modern'">详情</span>
        </button>
        <button class="card-btn" @click="emit('rename', d)" title="改名" aria-label="改名">
          <svg viewBox="0 0 20 20" fill="currentColor"><path d="M13.586 3.586a2 2 0 112.828 2.828l-.793.793-2.828-2.828.793-.793zM11.379 5.793L3 14.172V17h2.828l8.38-8.379-2.83-2.828z"/></svg>
          <span v-if="layout.mode==='modern'">改名</span>
        </button>
        <button class="card-btn" @click="emit('set-group', d)" title="分组" aria-label="分组">
          <svg viewBox="0 0 20 20" fill="currentColor"><path fill-rule="evenodd" d="M17.707 9.293a1 1 0 010 1.414l-7 7a1 1 0 01-1.414 0l-7-7A.997.997 0 012 10V5a3 3 0 013-3h5c.256 0 .512.098.707.293l7 7zM5 6a1 1 0 100-2 1 1 0 000 2z" clip-rule="evenodd"/></svg>
          <span v-if="layout.mode==='modern'">分组</span>
        </button>
        <button class="card-btn danger" @click="emit('delete', d)" title="删除" aria-label="删除">
          <svg viewBox="0 0 20 20" fill="currentColor"><path fill-rule="evenodd" d="M9 2a1 1 0 00-.894.553L7.382 4H4a1 1 0 000 2v10a2 2 0 002 2h8a2 2 0 002-2V6a1 1 0 100-2h-3.382l-.724-1.447A1 1 0 0011 2H9zM7 8a1 1 0 012 0v6a1 1 0 11-2 0V8zm5-1a1 1 0 00-1 1v6a1 1 0 102 0V8a1 1 0 00-1-1z" clip-rule="evenodd"/></svg>
          <span v-if="layout.mode==='modern'">删除</span>
        </button>
      </div>

      <div class="card-ops" :class="{expanded: expandedId===d.id}">
        <button class="card-op-btn" @click="pingOne(d)" title="探活（成功刷新在线状态）">探活</button>
        <button type="button" class="card-op-btn" :disabled="d.status !== 'online'" @click="emit('ota-one', d)" :aria-label="'检查 ' + d.ip + ' 固件版本'">OTA</button>
        <button v-if="layout.mode==='modern'" type="button" class="card-op-btn more-ops" :aria-expanded="expandedId===d.id"
          @click="expandedId=expandedId===d.id ? null : d.id">{{expandedId===d.id?'收起 ▴':'更多 ▾'}}</button>
        <button class="card-op-btn danger" :disabled="restartBusy || d.status !== 'online'" :title="d.status !== 'online' ? '设备离线，无法重启' : '重启整机（需确认）'" @click="restartOne(d)">重启</button>
        <button type="button" class="card-op-btn danger" :disabled="restartBusy || d.status !== 'online'" @click="slotRestartOne(d, 1)" title="重启 SIM1 卡槽（需确认）">卡1重启</button>
        <button type="button" class="card-op-btn danger" :disabled="restartBusy || d.status !== 'online'" @click="slotRestartOne(d, 2)" title="重启 SIM2 卡槽（需确认）">卡2重启</button>
      </div>

      <div class="drag-hint" v-if="dragOverId === d.id">
        拖放到此处分组
      </div>
    </div>
  </div>
</template>

<style scoped>
.card-checkbox { background: none; border: none; padding: 2px; cursor: pointer; }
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
.card-ops {
  display: flex;
  border-top: 1px solid var(--border);
}
.card-op-btn {
  flex: 1;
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
  background: rgba(255,255,255,0.03);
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
