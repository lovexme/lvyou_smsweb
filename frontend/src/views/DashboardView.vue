<template>
  <div class="dashboard page-shell">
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

    <StatsGrid
      :online="onlineCount"
      :offline="offlineCount"
      :total="devicesStore.devicesTotal"
      :sim-count="devicesStore.numbersTotal"
    />
    <p v-if="devicesStore.devicesStale" class="device-status-stale" role="status">
      {{ devicesStore.devicesUpdatedAt
        ? '暂时无法获取设备状态，显示上次结果（' + new Date(devicesStore.devicesUpdatedAt).toLocaleTimeString() + '）。'
        : '暂时无法获取设备状态，当前在线和离线数量未确认。' }}
    </p>

    <MessagePanel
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

    <div class="toolbar">
      <div class="toolbar-left">
        <input v-model="searchText" aria-label="搜索设备" class="search-input" placeholder="搜索设备/IP/MAC/号码..." />
        <select v-model="groupFilter" aria-label="分组筛选" class="filter-select">
          <option value="all">全部分组</option>
          <option v-for="g in uniqueGroups.filter(x => x !== 'all')" :key="g" :value="g">{{ g }}</option>
        </select>
        <select v-model="sortMode" aria-label="设备排序" class="filter-select" @change="persistSort">
          <option value="default">默认排序</option>
          <option value="online">在线优先</option>
          <option value="signal">信号最强</option>
          <option value="name">按名称</option>
        </select>
        <div class="view-toggle" role="group" aria-label="设备显示方式">
          <button type="button" :class="['toolbar-btn', { active: viewMode === 'card' }]" :aria-pressed="viewMode === 'card'" @click="setView('card')">卡片</button>
          <button type="button" :class="['toolbar-btn', { active: viewMode === 'list' }]" :aria-pressed="viewMode === 'list'" @click="setView('list')">列表</button>
        </div>
      </div>
      <div v-if="selectedCount" class="toolbar-right" role="group" aria-label="批量操作">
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
        <span aria-hidden="true" :class="['checkbox', { checked: currentPageSelectedCount > 0 && currentPageSelectedCount === filteredDevices.length }]">
          {{ currentPageSelectedCount > 0 && currentPageSelectedCount === filteredDevices.length ? '✓' : (currentPageSelectedCount > 0 ? '−' : '') }}
        </span>
        <input
          type="checkbox"
          :checked="currentPageSelectedCount === filteredDevices.length && filteredDevices.length > 0"
          :indeterminate="currentPageSelectedCount > 0 && currentPageSelectedCount < filteredDevices.length"
          @change="toggleSelectAll"
          class="sr-only" :disabled="!filteredDevices.length"
        />
        <span class="select-text">
          {{ selectAllText }}
        </span>
      </label>
      <div
        v-if="selectedCount || probeTotal || devicesStore.devicesTotal > filteredDevices.length"
        class="selection-actions"
      >
        <button v-if="selectedCount || probeTotal" class="batch-cancel" :disabled="!!probeTotal" @click="probeSelected">
          {{ probeTotal ? '探活中 ' + probeDone + '/' + probeTotal : '探活所选' }}
        </button>
        <button
          v-if="devicesStore.devicesTotal > filteredDevices.length"
          class="batch-cancel"
          :disabled="!!probeTotal"
          @click="selectFilteredAll"
        >
          选择筛选结果（{{ devicesStore.devicesTotal }} 台）
        </button>
        <button v-if="selectedCount > currentPageSelectedCount" class="batch-cancel" @click="devicesStore.keepVisibleSelection()">仅保留本页</button>
        <button v-if="selectedCount" class="batch-cancel" @click="devicesStore.clearSelection()">取消选择</button>
      </div>
    </div>

    <details v-if="selectedCount" class="selection-details">
      <summary>核对所选设备 · 本页 {{ currentPageSelectedCount }} 台<span v-if="selectedCount > currentPageSelectedCount">，另有 {{ selectedCount - currentPageSelectedCount }} 台在其他页</span></summary>
      <ul>
        <li v-for="id in selectedIds" :key="id">
          #{{ id }} {{ devicesStore.selectedLabels[id] }}
          <button class="toolbar-btn" :aria-label="'移除所选设备 #' + id" @click="devicesStore.toggleSelect(id)">移除</button>
        </li>
      </ul>
    </details>

    <p v-if="!filteredDevices.length && devicesStore.loading" class="empty-state compact" role="status">加载中…</p>
    <DeviceGrid
      v-else-if="(filteredDevices.length || !devicesStore.devicesStale)"
      :devices="filteredDevices"
      :sort-mode="sortMode"
      :view="viewMode"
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
      :loading="devicesStore.loading"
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
      @retry="retryWifiFailed"
      @close="closeWifiModal"
    />

    <OtaModal
      v-if="showOtaModal"
      :results="otaResults"
      :loading="otaChecking"
      :upgrading="otaUpgrading"
      :phase-text="otaPhaseText"
      :upgrade-launched="otaUpgradeLaunched"
      @check="checkOta"
      @upgrade="upgradeOta"
      @resolve="resolvePending"
      @retry="retryOtaFailed"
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
      <div v-modal-focus role="dialog" aria-modal="true" :aria-label="restartTitle" class="modal modal-lg">
        <div class="modal-header">
          <h3>{{ restartTitle }}</h3>
          <button type="button" aria-label="关闭" class="modal-close" @click="closeRestartResults">×</button>
        </div>
        <div class="modal-body">
          <p class="modal-hint">成功表示重启命令已下发，设备恢复情况以刷新后在线状态为准。</p>
          <div class="preview-list">
            <div v-for="r in restartResults" :key="r.id" class="preview-item">
              <span class="preview-ip">{{ r.ip || ('#' + r.id) }}</span>
              <span v-if="r.ok && r.status === 'completed'" class="preview-status ok">已完成</span>
              <span v-else-if="r.ok && r.status === 'accepted'" class="preview-status ok">已受理，等待确认</span>
              <span v-else-if="r.ok" class="preview-status ok">已下发</span>
              <span v-else class="preview-status result-error">{{ r.error || r.detail || '下发失败' }}</span>
            </div>
          </div>
        </div>
        <div class="modal-footer">
          <FailedRetryBar :results="restartResults" @retry="retryFromResults" />
          <button class="btn-cancel" @click="closeRestartResults">关闭</button>
        </div>
      </div>
    </div>

    <!-- 批量 SIM 配置 -->
    <div v-if="showSimModal" class="modal-overlay" @click.self="closeSimModal">
      <div v-modal-focus role="dialog" aria-modal="true" aria-label="批量 SIM 配置" class="modal" :class="{ 'modal-lg': simPerDevice }">
        <div class="modal-header">
          <h3>批量 SIM 配置（{{ simTargetCount }} 台）</h3>
          <button type="button" aria-label="关闭" class="modal-close" :disabled="simBusy" @click="closeSimModal">×</button>
        </div>
        <div class="modal-body">
          <div class="tab-bar" role="group" aria-label="SIM 配置方式">
            <button type="button" class="tab-btn" :class="{ active: !simPerDevice }" :aria-pressed="!simPerDevice"
              :disabled="simBusy" @click="setSimPerDevice(false)">统一设置</button>
            <button type="button" class="tab-btn" :class="{ active: simPerDevice }" :aria-pressed="simPerDevice"
              :disabled="simBusy" @click="setSimPerDevice(true)">逐台编辑</button>
          </div>
          <template v-if="!simPerDevice">
            <div v-for="(slot, index) in simSlots" :key="index" class="sim-edit">
              <label>SIM{{ index + 1 }}
                <select v-model="slot.action" class="filter-select" :disabled="simBusy" @change="slot.number = ''">
                  <option value="keep">保持不变</option>
                  <option value="set">修改号码</option>
                  <option value="clear">清空号码</option>
                </select>
              </label>
              <input v-if="slot.action === 'set'" v-model="slot.number" :aria-label="'SIM' + (index + 1) + ' 号码'"
                class="form-input" :disabled="simBusy" placeholder="5–15 位数字，可带 +" inputmode="tel" />
            </div>
            <p class="modal-hint">更改将应用到所选的 {{ simTargetCount }} 台设备。保持不变的卡槽以每台设备的实时读数为准，写入后逐台核对。</p>
          </template>
          <template v-else>
            <div class="sim-perdevice" role="group" aria-label="逐台 SIM 号码">
              <div class="sim-perdevice-row sim-perdevice-head">
                <span>设备</span><span>SIM1</span><span>SIM2</span>
              </div>
              <div v-for="row in simDeviceRows" :key="row.id" class="sim-perdevice-row">
                <span class="sim-perdevice-name" :title="row.label">{{ row.label }}</span>
                <input v-model="row.sim1" class="form-input" :aria-label="'SIM1 号码 ' + row.label" :disabled="simBusy"
                  placeholder="留空=清空" inputmode="tel" />
                <input v-model="row.sim2" class="form-input" :aria-label="'SIM2 号码 ' + row.label" :disabled="simBusy"
                  placeholder="留空=清空" inputmode="tel" />
              </div>
            </div>
            <p class="modal-hint">逐台修改：只下发有改动的设备，留空表示清空该卡槽（需再次确认），未改动的设备不下发。{{ simPendingCount ? `待修改 ${simPendingCount} 台。` : '当前没有改动。' }}</p>
          </template>
          <div v-if="simResults.length" class="preview-list">
            <div v-for="r in simResults" :key="r.id" class="preview-item">
              <span class="preview-ip">{{ r.ip || ('#' + r.id) }}</span>
              <span v-if="r.ok" class="preview-status ok">成功{{ r.verified ? '（已回读验证）' : '' }}</span>
              <span v-else class="preview-status result-error">{{ r.error || 'SIM配置失败' }}</span>
            </div>
          </div>
          <FailedRetryBar :results="simResults" @retry="retryFromResults" />
        </div>
        <div class="modal-footer">
          <button class="btn-cancel" :disabled="simBusy" @click="closeSimModal">取消</button>
          <button class="btn-confirm"
            :disabled="simBusy || (simPerDevice ? !simPendingCount : simSlots.every(s => s.action === 'keep'))"
            @click="applySimBatch">
            {{ simBusy ? '配置中...' : simPerDevice ? `确认修改 ${simPendingCount} 台` : `确认配置 ${simTargetCount} 台` }}
          </button>
        </div>
      </div>
    </div>

    <!-- 批量转发配置（基础转发） -->
    <div v-if="showForwardModal && !showEnhancedForward" class="modal-overlay" @click.self="closeForwardModal">
      <div v-modal-focus role="dialog" aria-modal="true" aria-label="批量转发配置" class="modal">
        <div class="modal-header">
          <h3>批量转发配置（{{ forwardTargetCount }} 台）</h3>
          <button type="button" aria-label="关闭" class="modal-close" :disabled="forwardBusy" @click="closeForwardModal">×</button>
        </div>
        <div class="modal-body">
          <div class="tab-bar" role="group" aria-label="转发模式">
            <button class="tab-btn active" aria-pressed="true">基础转发</button>
            <button class="tab-btn" :disabled="forwardBusy" @click="openEnhancedForward">增强转发</button>
          </div>
          <p class="modal-hint">基础地址与增强方式（Bark、SMTP、Webhook 等）互斥。切换前请记录原配置，以免影响面板接收。</p>
          <input v-model="forwardUrlInput" aria-label="转发地址" class="form-input" placeholder="转发地址 forwardUrl（http/https）" />
          <input v-model="notifyUrlInput" aria-label="通知地址" class="form-input" placeholder="通知地址 notifyUrl（http/https）" />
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
          <FailedRetryBar :results="forwardResults" @retry="retryFromResults" />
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
      :device-ids="enhancedSelection.ids"
      :expected-instances="enhancedSelection.instances"
      @basic="showEnhancedForward = false"
      @close="showEnhancedForward = false; closeForwardModal()"
    />

    <!-- Confirm/Prompt 已上移 App 根挂载（F2），此处勿重复挂载 -->
  </div>
</template>

<script setup>
import { ref, computed, onMounted, onUnmounted } from 'vue'
import { useRouter } from 'vue-router'
import { storeToRefs } from 'pinia'
import {
  useAuthStore,
  useDevicesStore,
  useDialogStore,
  useNoticeStore,
  useScanStore
} from '../stores'
import { probeSelection } from '../utils/batchProbe'
import { BATCH_MAX, apiErrorText, pingDevice } from '../api/endpoints'
import { currentSessionGeneration } from '../api/client'
import { forwardResultKind, forwardResultLabel } from '../utils/v511'
import AppHeader from '../components/AppHeader.vue'
import StatsGrid from '../components/StatsGrid.vue'
import MessagePanel from '../components/MessagePanel.vue'
import DeviceGrid from '../components/DeviceGrid.vue'
import Pagination from '../components/Pagination.vue'
import WifiModal from '../components/WifiModal.vue'
import FailedRetryBar from '../components/FailedRetryBar.vue'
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

// v5.9.9：设备排序偏好（本地保存，置顶列表在 DeviceGrid 内同样本地保存）。
const SORT_KEY = 'lvyou.deviceSort'
function readSort() {
  try { return localStorage.getItem(SORT_KEY) || 'default' } catch { return 'default' }
}
const sortMode = ref(readSort())
function persistSort() {
  try { localStorage.setItem(SORT_KEY, sortMode.value) } catch { /* 隐私模式忽略 */ }
}

// v5.9.9：卡片/列表显示方式，同样本地保存。
const VIEW_KEY = 'lvyou.deviceView'
function readView() {
  try { return localStorage.getItem(VIEW_KEY) === 'list' ? 'list' : 'card' } catch { return 'card' }
}
const viewMode = ref(readView())
function setView(mode) {
  viewMode.value = mode
  try { localStorage.setItem(VIEW_KEY, mode) } catch { /* 隐私模式忽略 */ }
}

// 全局 loading 仅供 DetailModal/useDetail 旧链路；其余动作各自 busy，
// 避免单布尔竞态（一个动作结束清掉另一个动作的 loading）。
const loading = useLoading()
const { isDark, toggleTheme } = useTheme()

const {
  refresh,
  selectFailedResults,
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
  simSlots,
  simPerDevice,
  simDeviceRows,
  simPendingCount,
  setSimPerDevice,
  simResults,
  simBusy,
  openSimModal,
  closeSimModal,
  applySimBatch,
  showForwardModal,
  forwardTargetCount,
  forwardSelectionSnapshot,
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
  closeOtaModal,
  checkOta,
  resolvePending,
  upgradeOta
} = useOta()
const { showConfigModal, configBusy, openConfigModal } = useConfigBatch()
const { showDetailModal, deviceDetail, showDetail, closeDetailModal, saveSimSingle, updateDetailSim } = useDetail()

const batchSlot = ref(1)

// 失败项重选：把勾选换成失败设备，关掉承载结果的弹窗，方便直接再次下发。
function retryFromResults(ids) {
  const count = selectFailedResults(ids)
  if (!count) return false
  showRestartResults.value = false
  closeSimModal()
  if (!forwardBusy.value) closeForwardModal()
  return true
}
function retryWifiFailed(ids) {
  if (retryFromResults(ids)) closeWifiModal()
}
function retryOtaFailed(ids) {
  if (retryFromResults(ids)) closeOtaModal()
}
// 增强转发入口：从普通转发弹窗切换（同一批已选设备），
// 普通转发=基础 forwardUrl/notifyUrl，增强=全 method 分支+预览绑定。
const showEnhancedForward = ref(false)
const enhancedSelection = ref({ ids: [], instances: {} })
function openEnhancedForward() {
  enhancedSelection.value = forwardSelectionSnapshot()
  showEnhancedForward.value = true
}

// P1-14：会话失效/登出关增强转发弹窗（卸载即清其表单密钥）并
// 复位卡槽选择；其余模块级状态由各 composable 自行清理。
const probeTotal = ref(0)
const probeDone = ref(0)
let probeGeneration = 0
async function probeSelected() {
  if (probeTotal.value || !selectedIds.value.length) return
  const ids = [...selectedIds.value]
  const instances = Object.fromEntries(ids.map(id => [id, devicesStore.selectedInstances[id]]))
  if (ids.some(id => !instances[id])) {
    useNoticeStore().set('部分设备身份缺失，请刷新列表并重新勾选。', 'warn')
    return
  }
  const generation = ++probeGeneration
  const active = () => generation === probeGeneration && dashboardMounted && authStore.authed
  const notice = useNoticeStore()
  probeTotal.value = ids.length
  probeDone.value = 0
  let unverified = 0
  try {
    const checkedPing = async id => {
      const resp = await pingDevice(id, instances[id])
      if (resp?.data?.ok !== true || resp.data.instance_id !== instances[id]) return { data: { ok: false } }
      if (resp.data.identity_verified !== true) unverified++
      return resp
    }
    const { finished, failed } = await probeSelection(ids, checkedPing, active,
      count => { probeDone.value = count })
    if (!active()) return
    await devicesStore.refresh()
    if (!active() || devicesStore.devicesStale) return
    const summary = '设备可达 ' + (finished - failed.length) + '/' + finished +
      (unverified ? '（其中 ' + unverified + ' 台硬件身份未核实）' : '')
    const detail = failed.length ? '，未确认设备 #' + failed.slice(0, 5).join('、#') + (failed.length > 5 ? ' 等' : '') : ''
    notice.set(summary + detail, failed.length || unverified ? 'warn' : 'ok')
  } finally {
    if (generation === probeGeneration) probeTotal.value = 0
  }
}

const _unregisterSessionReset = registerSessionReset(() => {
  probeGeneration++
  probeTotal.value = 0
  showEnhancedForward.value = false
  enhancedSelection.value = { ids: [], instances: {} }
  batchSlot.value = 1
})
// 仅当前可见、已登录的设备页刷新列表快照，不触发后台设备探活。
let deviceStatusTimer
let dashboardMounted = false
const isVisibleDashboard = () => dashboardMounted && !document.hidden && authStore.authed &&
  router.currentRoute.value.path === '/dashboard'
function refreshVisibleDeviceStatus() {
  void devicesStore.refreshDeviceStatus(isVisibleDashboard)
}
onMounted(() => {
  dashboardMounted = true
  deviceStatusTimer = setInterval(refreshVisibleDeviceStatus, 45000)
  document.addEventListener('visibilitychange', refreshVisibleDeviceStatus)
})
onUnmounted(() => {
  dashboardMounted = false
  clearInterval(deviceStatusTimer)
  document.removeEventListener('visibilitychange', refreshVisibleDeviceStatus)
  _unregisterSessionReset()
  closeDetailModal()
})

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

// 设备选择器：按当前筛选（搜索词 + 分组）跨页选中，超过批量上限时只取前 64 台。
async function selectFilteredAll() {
  if (probeTotal.value) return
  try {
    const result = await devicesStore.selectFiltered()
    if (!result) return
    const toast = useNoticeStore()
    if (!result.total) {
      toast.set('当前筛选结果为空，没有可选设备', 'warn')
      return
    }
    toast.set(
      result.truncated
        ? `筛选结果 ${result.total} 台，超过单次批量上限 ${BATCH_MAX} 台，已选择前 ${result.selected} 台`
        : `已选择筛选结果 ${result.selected} 台`,
      result.truncated ? 'warn' : 'ok'
    )
  } catch (e) {
    useNoticeStore().set(apiErrorText(e, '选择筛选结果失败'), 'err')
  }
}

async function confirmResend() {
  const generation = currentSessionGeneration()
  const expected = [commMode.value, fromSelected.value, toPhone.value, content.value, smsPending.value]
  const ok = await dialogStore.confirm({
    title: '确认再发一条短信？', danger: true, confirmText: '再次发送',
    message: '本次将使用新的请求号。如果上一条已经发出，对方可能收到两条短信。'
  })
  if (!ok || !dashboardMounted || authStore.status !== 'authed' || generation !== currentSessionGeneration()) return
  const unchanged = () => expected[4] && [commMode.value, fromSelected.value, toPhone.value, content.value, smsPending.value]
    .every((value, index) => value === expected[index])
  if (!unchanged()) {
    useNoticeStore().set('短信表单或上次状态已变化，请重新确认是否再次发送。', 'warn')
    return
  }
  // Explicit retransmission may cost another message. Recheck the live
  // session because another tab can replace the shared cookie without a
  // local logout event; a failed /me check must not authorize a resend.
  const sameSession = await authStore.verifyCurrentSession()
  if (!dashboardMounted || authStore.status !== 'authed' || generation !== currentSessionGeneration()) return
  if (!sameSession || !unchanged()) {
    useNoticeStore().set('无法确认当前会话或表单已变化，本次未重新发送。', 'warn')
    return
  }
  await sendAgain()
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

onMounted(async () => {
  // restore 三态：authed 拉数据；guest 跳登录；unknown（断网/5xx）
  // 不销毁会话、不踢登录，提示后仍尝试拉数据核对。
  const ok = await authStore.restore()
  if (ok) {
    void scanStore.restore()
    const current = router.currentRoute.value
    const { deviceId, ...rest } = current.query
    // 告警定位使用数据库主键。列表筛选、重名和分页都不影响详情。
    if (current.path === '/dashboard' && typeof deviceId === 'string' &&
        /^[1-9]\d*$/.test(deviceId) && Number.isSafeInteger(Number(deviceId))) {
      await router.replace({ path: '/dashboard', query: rest })
      if (router.currentRoute.value.path === '/dashboard' && authStore.authed) {
        void showDetail({ id: Number(deviceId) })
      }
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
.view-toggle { display: inline-flex; gap: 4px; }
.view-toggle .toolbar-btn.active { color: var(--primary); border-color: var(--primary); background: var(--primary-glow); }
.sim-edit { display:flex; align-items:center; gap:10px; flex-wrap:wrap; margin-bottom:12px }
.sim-edit label { display:flex; align-items:center; gap:8px }
.sim-edit .form-input { flex:1 1 150px; min-width:0 }
.device-status-stale { margin: 0 0 12px; font-size: .9rem; }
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
.sim-perdevice {
  display: flex;
  flex-direction: column;
  gap: 8px;
  max-height: 300px;
  overflow-y: auto;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  padding: 8px;
  background: var(--bg-input);
}
.sim-perdevice-row {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) minmax(0, 1fr);
  gap: 8px;
  align-items: center;
}
.sim-perdevice-head {
  font-size: 12px;
  color: var(--text-muted);
  font-weight: 500;
  position: sticky;
  top: 0;
  background: var(--bg-input);
}
.sim-perdevice-name {
  font-size: 13px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.sim-perdevice-row .form-input { min-width: 0; }
@media (max-width: 640px) {
  .sim-perdevice-row { grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); }
  .sim-perdevice-name { grid-column: 1 / -1; }
  .sim-perdevice-head { display: none; }
}
</style>

<style scoped>
.sim-edit { display:flex; align-items:center; gap:10px; flex-wrap:wrap; margin-bottom:12px }
.sim-edit label { display:flex; align-items:center; gap:8px }
.sim-edit .form-input { flex:1 1 150px; min-width:0 }
.selection-details { margin: 0 0 12px; color: var(--text-muted); font-size: 13px; overflow-wrap: anywhere; }
.selection-details summary { cursor: pointer; padding: 6px 0; }
.selection-details span { color: var(--warning, #b45309); font-weight: 600; }
.selection-details ul { list-style: none; padding: 0; max-height: 13rem; overflow: auto; }
.selection-details li { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 4px; }
.selection-details button { flex-shrink: 0; }
</style>
