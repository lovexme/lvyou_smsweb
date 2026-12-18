<template>
  <div class="dashboard page-shell">
    <AppHeader
      @unread="unread = $event"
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

    <StatsGrid
      :unread="unread"
      :online="onlineCount"
      :offline="offlineCount"
      :total="devicesStore.devicesTotal"
      :sim-count="devicesStore.numbersTotal"
    />

    <MessagePanel
      ref="composer"
      v-model:mode="commMode"
      v-model:sender="fromSelected"
      v-model:dial-sender="dialSender"
      v-model:to-phone="toPhone"
      v-model:content="content"
      v-model:dial-phone="dialPhone"
      v-model:tts-text="ttsText"
      v-model:duration="dialDuration"
      :sending="sending"
      :dialing="dialing"
      :checking-dial-card="checkingDialCard"
      :hanging-up="hangingUp"
      :sms-pending="smsPending"
      :dial-status-text="dialStatusText"
      :dial-status-tone="dialStatusTone"
      :hangup-status-text="hangupStatusText"
      :hangup-status-tone="hangupStatusTone"
      @send="() => send()"
      @send-again="confirmResend"
      @dial="dial"
      @hangup="hangup"
    />

    <div ref="controls" class="device-controls">
      <div v-if="otaGuide" class="ota-guide">
        勾选目标设备，再点 OTA 检查版本。升级需要单独确认。
        <button type="button" class="fold" @click="otaGuide = false">知道了</button>
      </div>
      <div class="toolbar">
        <div class="toolbar-left">
          <input v-model="searchText" class="search-input" aria-label="搜索设备" placeholder="搜索设备/IP/MAC/号码..." />
          <select v-model="groupFilter" aria-label="筛选设备分组" class="filter-select">
            <option value="all">全部分组</option>
            <option v-for="g in uniqueGroups.filter(x => x !== 'all')" :key="g" :value="g">{{ g }}</option>
          </select>
        </div>
        <div v-if="layout.mode!=='modern' || selectedCount" class="toolbar-right">
          <button class="toolbar-btn" @click="openWifiModal" :disabled="selectedCount === 0 || wifiBusy">WiFi</button>
          <button class="toolbar-btn" @click="openOtaModal" :disabled="selectedCount === 0 || otaChecking || otaUpgrading">OTA</button>
          <button class="toolbar-btn" @click="openConfigModal" :disabled="selectedCount === 0 || configBusy">配置</button>
          <button class="toolbar-btn" @click="openSimModal" :disabled="selectedCount === 0 || simBusy">SIM</button>
          <button class="toolbar-btn" @click="openForwardModal" :disabled="selectedCount === 0 || forwardBusy">转发</button>
          <button class="toolbar-btn danger" @click="batchRestartSelected" :disabled="selectedCount === 0 || restartBusy">
            {{ restartBusy ? '重启下发中...' : '重启' }}
          </button>
          <span class="slot-restart-group">
            <select v-model.number="batchSlot" class="filter-select slot-select" :disabled="restartBusy" title="批量卡槽重启的卡槽">
              <option :value="1">SIM1</option>
              <option :value="2">SIM2</option>
            </select>
            <button class="toolbar-btn danger" @click="batchSlotRestartSelected(batchSlot)" :disabled="selectedCount === 0 || restartBusy">
              卡槽重启
            </button>
          </span>
          <button class="toolbar-btn danger" @click="batchDeleteSelected" :disabled="selectedCount === 0">删除</button>
        </div>
      </div>

      <div class="select-bar">
        <label class="select-all-label">
          <span :class="['checkbox', { checked: currentPageSelectedCount > 0 && currentPageSelectedCount === filteredDevices.length }]">
            {{ currentPageSelectedCount > 0 && currentPageSelectedCount === filteredDevices.length ? '✓' : (currentPageSelectedCount > 0 ? '−' : '') }}
          </span>
          <input
            type="checkbox"
            :checked="currentPageSelectedCount === filteredDevices.length && filteredDevices.length > 0"
            :indeterminate="currentPageSelectedCount > 0 && currentPageSelectedCount < filteredDevices.length"
            @change="toggleSelectAll"
            class="select-native"
          />
          <span class="select-text">
            {{ selectAllText }}
          </span>
        </label>
        <span v-if="selectedCount > currentPageSelectedCount" class="outside-count">含本页外 {{ selectedCount - currentPageSelectedCount }} 台</span>
        <button v-if="selectedCount > 0" class="batch-cancel" @click="devicesStore.clearSelection()">取消选择</button>
        <div class="density-row"><LayoutPicker density /></div>
      </div>
    </div>

    <div v-if="layout.mode!=='modern'" class="tab-bar">
      <button :class="['tab-btn', { active: activeTab === 'devices' }]" @click="activeTab = 'devices'">
        设备列表 ({{ devicesStore.devicesTotal }})
      </button>
      <button :class="['tab-btn', { active: activeTab === 'numbers' }]" @click="$router.push('/numbers')">
        号码列表 ({{ devicesStore.numbersTotal }})
      </button>
    </div>

    <DeviceGrid
      @compose="chooseSim"
      @ota-one="openOtaSingle"
      v-if="activeTab === 'devices'"
      :devices="filteredDevices"
      :selected-ids="selectedIds"
      :empty-text="searchText || groupFilter !== 'all' ? '无符合筛选的设备' : '暂无设备，请先扫描'"
      :show-empty-scan="!searchText && groupFilter === 'all'"
      @toggle-select="toggleSelect"
      @show-detail="showDetail"
      @rename="renameDevice"
      @set-group="setGroup"
      @delete="deleteDevice"
    />

    <Pagination
      v-if="activeTab === 'devices'"
      :page="devicesStore.devicesPage"
      :pages="devicesStore.devicesPages"
      :page-size="devicesStore.devicesPageSize"
      :total="devicesStore.devicesTotal"
      @change="devicesStore.setDevicesPage"
    />

    <WifiModal
      v-if="showWifiModal"
      v-model:ssid="wifiSsid"
      v-model:password="wifiPwd"
      :results="wifiPreviewResults"
      :apply-results="wifiApplyResults"
      :loading="wifiBusy"
      :can-apply="wifiCanApply"
      :preview-stale="wifiPreviewStale"
      @preview="previewWifi"
      @apply="applyWifi"
      @close="closeWifiModal"
    />

    <OtaModal
      v-if="showOtaModal"
      :results="otaResults"
      :target-label="otaTargetLabel"
      :loading="otaChecking"
      :upgrading="otaUpgrading"
      :phase-text="otaPhaseText"
      :upgrade-launched="otaUpgradeLaunched"
      @check="checkOta"
      @upgrade="upgradeOta"
      @close="closeOtaModal"
    />

    <DetailModal
      v-if="showDetailModal && deviceDetail"
      :detail="deviceDetail"
      :loading="loading"
      @update-sim1="updateDetailSim('sim1number', $event)"
      @update-sim2="updateDetailSim('sim2number', $event)"
      @save="saveSimSingle"
      @close="closeDetailModal"
    />

    <ConfigModal v-if="showConfigModal" />

    <!-- 批量重启/卡槽重启逐台结果（部分失败保留明细，手动关闭） -->
    <div v-if="showRestartResults" class="modal-overlay" @click.self="closeRestartResults">
      <div class="modal modal-lg">
        <div class="modal-header">
          <h3>{{ restartTitle }}</h3>
          <button class="modal-close" @click="closeRestartResults">×</button>
        </div>
        <div class="modal-body">
          <p class="modal-hint">成功表示重启命令已下发，设备恢复情况以刷新后在线状态为准。</p>
          <div class="preview-list">
            <div v-for="r in restartResults" :key="r.id" class="preview-item">
              <span class="preview-ip">{{ r.ip || ('#' + r.id) }}</span>
              <span v-if="r.status === 'completed'" class="preview-status ok">已完成</span>
              <span v-else-if="r.status === 'accepted'" class="preview-status ok">已受理，等待确认</span>
              <span v-else-if="r.ok" class="preview-status ok">已下发</span>
              <span v-else class="preview-status result-error">{{ r.error || r.detail || '下发失败' }}</span>
            </div>
          </div>
        </div>
        <div class="modal-footer">
          <button class="btn-cancel" @click="closeRestartResults">关闭</button>
        </div>
      </div>
    </div>

    <!-- 批量 SIM 配置 -->
    <div v-if="showSimModal" class="modal-overlay" @click.self="closeSimModal">
      <div class="modal">
        <div class="modal-header">
          <h3>批量 SIM 配置（{{ simTargetCount }} 台）</h3>
          <button class="modal-close" :disabled="simBusy" @click="closeSimModal">×</button>
        </div>
        <div class="modal-body">
          <input v-model="sim1Input" class="form-input" placeholder="SIM1 号码（留空清空）" inputmode="tel" />
          <input v-model="sim2Input" class="form-input" placeholder="SIM2 号码（留空清空）" inputmode="tel" />
          <p class="modal-hint">
            将把所选 {{ simTargetCount }} 台设备的卡号统一写为以上号码，写后回读验证，
            回读一致才回写数据库。逐台结果如下，失败台保留明细。
          </p>
          <div v-if="simResults.length" class="preview-list">
            <div v-for="r in simResults" :key="r.id" class="preview-item">
              <span class="preview-ip">{{ r.ip || ('#' + r.id) }}</span>
              <span v-if="r.ok" class="preview-status ok">成功{{ r.verified ? '（已回读验证）' : '' }}</span>
              <span v-else class="preview-status result-error">{{ r.error || 'SIM配置失败' }}</span>
            </div>
          </div>
        </div>
        <div class="modal-footer">
          <button class="btn-cancel" :disabled="simBusy" @click="closeSimModal">取消</button>
          <button class="btn-confirm" :disabled="simBusy" @click="applySimBatch">
            {{ simBusy ? '配置中...' : `确认配置 ${simTargetCount} 台` }}
          </button>
        </div>
      </div>
    </div>

    <!-- 批量转发配置（基础转发） -->
    <div v-if="showForwardModal" class="modal-overlay" @click.self="closeForwardModal">
      <div class="modal">
        <div class="modal-header">
          <h3>批量转发配置（{{ forwardTargetCount }} 台）</h3>
          <button class="modal-close" :disabled="forwardBusy" @click="closeForwardModal">×</button>
        </div>
        <div class="modal-body">
          <input v-model="forwardUrlInput" class="form-input" placeholder="转发地址 forwardUrl（http/https）" />
          <input v-model="notifyUrlInput" class="form-input" placeholder="通知地址 notifyUrl（http/https）" />
          <p class="modal-hint">
            将把所选 {{ forwardTargetCount }} 台设备的基础转发地址统一写为以上值。
            逐台结果如下，失败台保留明细。需要 Bark/SMTP/Webhook 等完整方式时，
            改用增强转发（与基础转发互斥，下发后以所选方式为准）。
          </p>
          <button
            class="toolbar-btn"
            :disabled="forwardBusy"
            @click="openEnhancedForward"
          >
            增强转发（Bark/SMTP/Webhook 等）→
          </button>
          <div v-if="forwardResults.length" class="preview-list">
            <div v-for="r in forwardResults" :key="r.id" class="preview-item">
              <span class="preview-ip">{{ r.ip || ('#' + r.id) }}</span>
              <!-- status 为 ok|failed|unconfirmed 业务状态，非 HTTP 码；
                   未确认单独展示且不计入成功（复核 04） -->
              <span
                :class="[
                  'preview-status',
                  forwardResultKind(r) === 'failed' ? 'result-error' : '',
                  forwardResultKind(r) === 'unconfirmed' ? 'result-unconfirmed' : ''
                ]"
              >{{ forwardResultLabel(r) }}</span>
            </div>
          </div>
        </div>
        <div class="modal-footer">
          <button class="btn-cancel" :disabled="forwardBusy" @click="closeForwardModal">取消</button>
          <button class="btn-confirm" :disabled="forwardBusy" @click="applyForwardBatch">
            {{ forwardBusy ? '配置中...' : `确认配置 ${forwardTargetCount} 台` }}
          </button>
        </div>
      </div>
    </div>

    <!-- 增强转发（v1.2 C路）：预览绑定确认集后逐台下发 -->
    <EnhancedForwardModal
      v-if="showEnhancedForward"
      :device-ids="selectedIds"
      @close="showEnhancedForward = false"
    />

    <!-- Confirm/Prompt 已上移 App 根挂载（F2），此处勿重复挂载 -->
  </div>
</template>

<script setup>
import { nextTick, ref, computed, onMounted, onUnmounted } from 'vue'
import { useRouter } from 'vue-router'
import { storeToRefs } from 'pinia'
import {
  useAuthStore,
  useDevicesStore,
  useDialogStore,
  useNoticeStore,
  useScanStore
} from '../stores'
import { BATCH_MAX } from '../api/endpoints'
import { forwardResultKind, forwardResultLabel } from '../utils/v511'
import LayoutPicker from '../components/LayoutPicker.vue'
import { useLayout } from '../composables/useLayout'
import { takeReplyDraft } from '../utils/replyDraft.js'
import { fetchNumbersPage } from '../api/endpoints'
import { rememberSenderLabel } from '../utils/senderLabelCache'
import AppHeader from '../components/AppHeader.vue'
import StatsGrid from '../components/StatsGrid.vue'
import MessagePanel from '../components/MessagePanel.vue'
import DeviceGrid from '../components/DeviceGrid.vue'
import Pagination from '../components/Pagination.vue'
import WifiModal from '../components/WifiModal.vue'
import OtaModal from '../components/OtaModal.vue'
import DetailModal from '../components/DetailModal.vue'
import ConfigModal from '../components/ConfigModal.vue'
import EnhancedForwardModal from '../components/EnhancedForwardModal.vue'
import { useLoading } from '../composables/useLoading'
import { useDeviceActions } from '../composables/useDeviceActions'
import { useMessaging } from '../composables/useMessaging'
import { useWifi } from '../composables/useWifi'
import { useOta } from '../composables/useOta'
import { useConfigBatch } from '../composables/useConfigBatch'
import { useDetail } from '../composables/useDetail'
import { useKeyboardShortcuts } from '../composables/useKeyboardShortcuts'
import { useTheme } from '../composables/useTheme'
import { registerSessionReset } from '../utils/sessionReset'

const layout = useLayout()
const unread = ref(null)
const composer = ref(null)
const controls = ref(null)
const otaGuide = ref(false)

async function chooseSim(device, slot, mode) {
  if (sending.value || dialing.value || hangingUp.value) {
    useNoticeStore().set('正在发送或通话中，请先完成或挂机再切换卡号', 'warn')
    return
  }
  const sim = device.sims?.['sim' + slot]
  if (!sim?.number || !sim.available || device.status !== 'online') return
  const key = [device.id, slot, sim.number].join('|')
  rememberSenderLabel(key, sim.number + ' (' + device.ip + ' · SIM' + slot + ')')
  if (mode === 'sms') fromSelected.value = key
  else dialSender.value = key
  commMode.value = mode
  layout.collapsed = false
  await nextTick()
  composer.value?.focusNumber()
}

const router = useRouter()
const authStore = useAuthStore()
const devicesStore = useDevicesStore()
const scanStore = useScanStore()
const dialogStore = useDialogStore()

const {
  devices,
  searchText,
  groupFilter,
  selectedIds,
  uniqueGroups,
  onlineCount,
  offlineCount,
  selectedCount,
  filteredDevices
} = storeToRefs(devicesStore)
const { scanning } = storeToRefs(scanStore)

// 全局 loading 仅供 DetailModal/useDetail 旧链路；其余动作各自 busy，
// 避免单布尔竞态（一个动作结束清掉另一个动作的 loading）。
const loading = useLoading()
const { isDark, toggleTheme } = useTheme()

const {
  refresh,
  startScanAdd,
  cancelScanAdd,
  toggleSelectAll,
  batchDeleteSelected,
  toggleSelect,
  renameDevice,
  setGroup,
  deleteDevice,
  restartBusy,
  showRestartResults,
  restartResults,
  restartTitle,
  closeRestartResults,
  batchRestartSelected,
  batchSlotRestartSelected,
  showSimModal,
  simTargetCount,
  sim1Input,
  sim2Input,
  simResults,
  simBusy,
  openSimModal,
  closeSimModal,
  applySimBatch,
  showForwardModal,
  forwardTargetCount,
  forwardUrlInput,
  notifyUrlInput,
  forwardResults,
  forwardBusy,
  openForwardModal,
  closeForwardModal,
  applyForwardBatch
} = useDeviceActions()
const {
  commMode,
  fromSelected,
  dialSender,
  toPhone,
  content,
  dialPhone,
  ttsText,
  dialDuration,
  sending,
  dialing,
  checkingDialCard,
  hangingUp,
  smsPending,
  dialStatusText,
  dialStatusTone,
  hangupStatusText,
  hangupStatusTone,
  send,
  sendAgain,
  dial,
  hangup
} = useMessaging()
const {
  showWifiModal,
  wifiSsid,
  wifiPwd,
  wifiPreviewResults,
  wifiApplyResults,
  wifiBusy,
  wifiCanApply,
  wifiPreviewStale,
  openWifiModal,
  closeWifiModal,
  previewWifi,
  applyWifi
} = useWifi()
const {
  showOtaModal,
  otaResults,
  otaUpgrading,
  otaChecking,
  otaPhaseText,
  otaUpgradeLaunched,
  openOtaModal,
  openOtaSingle,
  otaTargetLabel,
  closeOtaModal,
  checkOta,
  upgradeOta
} = useOta()
const { showConfigModal, configBusy, openConfigModal } = useConfigBatch()
const { showDetailModal, deviceDetail, showDetail, closeDetailModal, saveSimSingle, updateDetailSim } = useDetail()

const activeTab = ref('devices')
const batchSlot = ref(1)
// 增强转发入口：从普通转发弹窗切换（同一批已选设备），
// 普通转发=基础 forwardUrl/notifyUrl，增强=全 method 分支+预览绑定。
const showEnhancedForward = ref(false)
function openEnhancedForward() {
  closeForwardModal()
  showEnhancedForward.value = true
}

// P1-14：会话失效/登出关增强转发弹窗（卸载即清其表单密钥）并
// 复位页签/卡槽选择；其余模块级状态由各 composable 自行清理。
let active = true
onUnmounted(() => { active = false })
const _unregisterSessionReset = registerSessionReset(() => {
  active = false
  showEnhancedForward.value = false
  activeTab.value = 'devices'
  batchSlot.value = 1
})
onUnmounted(_unregisterSessionReset)

const currentPageSelectedCount = computed(
  () => devices.value.filter(d => selectedIds.value.includes(d.id)).length
)

// 全选提示与上限共存逻辑一致：达上限且本页有已选时，再点取消本页已选。
const selectAllText = computed(() => {
  if (selectedCount.value >= BATCH_MAX && currentPageSelectedCount.value > 0) {
    return `已选择 ${selectedCount.value}/${BATCH_MAX} 台（再次点击取消本页已选）`
  }
  if (selectedCount.value > 0) return `已选择 ${selectedCount.value}/${BATCH_MAX} 台`
  return `全选（批量上限 ${BATCH_MAX} 台）`
})

async function confirmResend() {
  const ok = await dialogStore.confirm({
    title: '确认再发一条短信？', danger: true, confirmText: '再次发送',
    message: '本次将使用新的请求号。如果上一条已经发出，对方可能收到两条短信。'
  })
  if (ok && authStore.status === 'authed') await sendAgain()
}

async function handleLogout() {
  await authStore.logout(true)
  router.push('/login')
}

// 快捷键防吞输入（F-21）：可编辑元素/弹窗打开时一律放行；
// Delete 原版无焦点检查直接弹批量删除，已移除（删除走按钮+确认）。
function _isEditableTarget() {
  const el = document.activeElement
  if (!el) return false
  const tag = el.tagName
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || el.isContentEditable
}
const shortcuts = {
  space: () => { if (!_isEditableTarget() && !dialogStore.isDialogOpen) toggleSelectAll() },
  'Ctrl+K': () => document.querySelector('.search-input')?.focus(),
  r: () => {
    if (_isEditableTarget() || dialogStore.isDialogOpen) return
    refresh()
  }
}
useKeyboardShortcuts(shortcuts)

async function restoreOriginalSender(draft) {
  let sender
  if (draft.deviceId && draft.slot) {
    try {
      const result = await fetchNumbersPage({ deviceId: draft.deviceId, pageSize: 2 })
      sender = result.items.find(item => item.deviceId === draft.deviceId &&
        item.slot === draft.slot && item.available === true && item.number)
    } catch { /* Leave the selector empty when the original slot cannot be verified. */ }
  }
  if (!active || fromSelected.value || commMode.value !== 'sms' ||
      toPhone.value !== draft.phone || content.value !== draft.content) return
  if (!sender) {
    useNoticeStore().set('原卡不可用或无法确认，请手动选择发送卡', 'warn')
    return
  }
  const key = [sender.deviceId, sender.slot, sender.number].join('|')
  rememberSenderLabel(key, sender.number + ' (' + sender.ip + ' · SIM' + sender.slot + ')')
  fromSelected.value = key
}

onMounted(async () => {
  const { compose, focus, deviceId } = router.currentRoute.value.query
  if (compose || focus || deviceId) router.replace({ query: {} })
  const draft = compose === 'sms' ? takeReplyDraft() : null
  if (draft && !sending.value) {
    fromSelected.value = ''
    toPhone.value = draft.phone
    content.value = draft.content
    restoreOriginalSender(draft)
  }
  if (compose === 'sms' || compose === 'dial') {
    commMode.value = compose
    layout.collapsed = false
    await nextTick()
    composer.value?.focusNumber()
  } else if (focus === 'ota') {
    otaGuide.value = true
    await nextTick()
    controls.value?.scrollIntoView({ block: 'start' })
  }
  // restore 三态：authed 拉数据；guest 跳登录；unknown（断网/5xx）
  // 不销毁会话、不踢登录，提示后仍尝试拉数据核对。
  const ok = await authStore.restore()
  if (!active) return
  if (ok) {
    if (typeof deviceId === 'string' && /^[1-9]\d*$/.test(deviceId) && Number.isSafeInteger(+deviceId)) {
      showDetail({ id: +deviceId })
    }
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
.dashboard { padding: 24px; max-width: 1440px; margin: 0 auto; }
.slot-restart-group {
  display: inline-flex;
  gap: 6px;
  align-items: center;
}
.slot-select {
  padding: 8px 6px;
}
.result-error {
  color: var(--danger, #ef4444);
}
.result-unconfirmed {
  color: var(--warning, #f59e0b);
  font-weight: 600;
}
.select-native {position:absolute;opacity:0;width:1px;height:1px}
.select-all-label:focus-within {outline:2px solid var(--primary);outline-offset:3px}
</style>
