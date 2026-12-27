<template>
  <div class="modal-overlay" @click.self="emit('close')">
    <div class="modal modal-xl" v-modal-focus role="dialog" aria-modal="true" aria-label="设备详情">
      <div class="modal-header">
        <h3>设备详情</h3>
        <button type="button" class="modal-close" aria-label="关闭" @click="emit('close')">×</button>
      </div>
      <div class="modal-body">
        <div class="detail-grid">
          <div class="detail-item"><span class="detail-label">设备ID</span><span>{{ device.devId || '-' }}</span></div>
          <div class="detail-item"><span class="detail-label">别名</span><span>{{ device.alias || '-' }}</span></div>
          <div class="detail-item"><span class="detail-label">IP 地址</span><span class="mono">{{ device.ip }}</span></div>
          <div class="detail-item"><span class="detail-label">MAC 地址</span><span class="mono">{{ device.mac || '-' }}</span></div>
          <div class="detail-item"><span class="detail-label">分组</span><span>{{ device.grp || 'auto' }}</span></div>
          <div class="detail-item">
            <span class="detail-label">状态</span>
            <span :class="['status-badge', device.status]">
              {{ device.status === 'online' ? '在线' : '离线' }}
            </span>
          </div>
          <div class="detail-item"><span class="detail-label">最近在线</span><span>{{ lastSeenText }}</span></div>
          <div class="detail-item"><span class="detail-label">在线来源</span><span>{{ lastSeenSourceText }}</span></div>
          <div class="detail-item"><span class="detail-label">硬件身份</span><span>{{ device.identity_conflict ? '身份冲突，请重新扫描' : detail.identity_verified === true ? '设备实时身份已核实' : '未实时核实' }}</span></div>
          <div class="detail-item"><span class="detail-label">最后心跳</span><span>{{ lastHeartbeatText }}</span></div>
          <!-- v5.1.1 复核 06：型号与固件分开、PLMN 与运营商分开，
               当前 WiFi/信号来自详情 current_wifi/signal（可能为空） -->
          <div class="detail-item"><span class="detail-label">硬件型号</span><span>{{ fields.model }}</span></div>
          <div class="detail-item"><span class="detail-label">固件版本</span><span>{{ fields.firmware }}</span></div>
          <div class="detail-item"><span class="detail-label">当前 WiFi</span><span>{{ fields.currentWifi }}</span></div>
          <div class="detail-item"><span class="detail-label">信号强度</span><span :style="{ color: signalColor(fields.signal) }">{{ signalLabel(fields.signal) }}</span></div>
          <div class="detail-item"><span class="detail-label">PLMN</span><span class="mono">{{ fields.plmn }}</span></div>
          <div class="detail-item"><span class="detail-label">运营商</span><span>{{ fields.operator }}</span></div>
          <div class="detail-item"><span class="detail-label">SIM1 号码</span><span class="mono">{{ device.sim1number || '-' }}</span></div>
          <div class="detail-item"><span class="detail-label">SIM1 运营商</span><span>{{ device.sim1operator || '-' }}</span></div>
          <div class="detail-item"><span class="detail-label">SIM2 号码</span><span class="mono">{{ device.sim2number || '-' }}</span></div>
          <div class="detail-item"><span class="detail-label">SIM2 运营商</span><span>{{ device.sim2operator || '-' }}</span></div>
        </div>

        <div class="sim-edit-section">
          <p class="sim-edit-title">编辑 SIM 卡号</p>
          <input :value="device.sim1number || ''" class="form-input" aria-label="SIM1 号码" placeholder="SIM1 号码" @input="emit('update-sim1', $event.target.value)" />
          <input :value="device.sim2number || ''" class="form-input" aria-label="SIM2 号码" placeholder="SIM2 号码" @input="emit('update-sim2', $event.target.value)" />
          <button class="btn-confirm" :disabled="loading" @click="emit('save')">保存卡号</button>
        </div>

        <!-- Top5：已存 WiFi（真数据 wifilist；wifi_error 区分拉取失败与无 WiFi） -->
        <section class="detail-section">
          <div class="detail-section-head">
            <h4>已存 WiFi</h4>
            <button class="btn-cancel btn-sm" :disabled="busy.wifi" @click="refreshWifi">
              {{ busy.wifi ? '拉取中...' : '重新拉取' }}
            </button>
          </div>
          <p v-if="detail.wifi_error" class="detail-error" role="alert">
            WiFi 列表拉取失败：{{ detail.wifi_error }}（不代表设备无已存 WiFi）
          </p>
          <p v-else-if="wifiItems.length === 0" class="detail-hint">无已存 WiFi</p>
          <ul v-else class="wifi-list">
            <li v-for="(item, i) in wifiItems" :key="wifiSsid(item) + '-' + i" class="wifi-item">
              <span class="wifi-ssid">
                {{ wifiSsid(item) || '(无 SSID)' }}
                <span v-if="isCurrentWifi(item, deviceForWifi)" class="status-badge online">当前连接</span>
              </span>
              <span v-if="wifiExtra(item)" class="detail-hint">{{ wifiExtra(item) }}</span>
              <button
                class="btn-cancel btn-sm danger-text"
                :disabled="busy.wifi || !wifiSsid(item)"
                @click="deleteWifiAction(item)"
              >删除</button>
            </li>
          </ul>
        </section>

        <!-- Top5：单台操作（重启/卡槽重启强确认，Ping 刷新派生状态） -->
        <section class="detail-section">
          <div class="detail-section-head"><h4>设备操作</h4></div>
          <div class="detail-actions">
            <button class="btn-cancel" :disabled="busy.ping" @click="pingAction">
              {{ busy.ping ? 'Ping 中...' : 'Ping 探活' }}
            </button>
            <button class="btn-cancel danger-text" :disabled="busy.restart" @click="restartDeviceAction">
              {{ busy.restart ? '下发中...' : '整机重启' }}
            </button>
            <button class="btn-cancel danger-text" :disabled="busy.slot1" @click="restartSlotAction(1)">
              {{ busy.slot1 ? '下发中...' : '重启卡槽 1' }}
            </button>
            <button class="btn-cancel danger-text" :disabled="busy.slot2" @click="restartSlotAction(2)">
              {{ busy.slot2 ? '下发中...' : '重启卡槽 2' }}
            </button>
          </div>
          <p class="detail-hint">重启命令下发不等于设备已恢复，恢复以 Ping 成功、状态回绿为准。</p>
        </section>

        <details class="advanced-diagnostics">
          <summary>高级诊断 · 设备状态、卡信息与 HTTP 日志</summary>
        <!-- Top5：stat（手动拉取，禁列表轮询） -->
        <section class="detail-section">
          <div class="detail-section-head">
            <h4>设备状态（stat）</h4>
            <button class="btn-cancel btn-sm" :disabled="busy.stat" @click="loadStat">
              {{ busy.stat ? '拉取中...' : '拉取状态' }}
            </button>
          </div>
          <p v-if="statError" class="detail-error" role="alert">{{ statError }}</p>
          <div v-else-if="statData !== null" class="detail-grid">
            <div v-for="[k, v] in kvEntries(statData)" :key="k" class="detail-item">
              <span class="detail-label">{{ k }}</span><span class="mono break-all">{{ v }}</span>
            </div>
          </div>
          <p v-else class="detail-hint">未拉取。stat 为单台排障入口，不做批量/定时轮询。</p>
          <p v-if="statNote" class="detail-hint">{{ statNote }}</p>
        </section>

        <!-- Top5：card（ICCID/IMSI 后端脱敏，原样展示） -->
        <section class="detail-section">
          <div class="detail-section-head">
            <h4>卡信息（card）</h4>
            <span class="detail-actions">
              <button class="btn-cancel btn-sm" :disabled="busy.card1" @click="loadCard(1)">
                {{ busy.card1 ? '拉取中...' : '拉取卡 1' }}
              </button>
              <button class="btn-cancel btn-sm" :disabled="busy.card2" @click="loadCard(2)">
                {{ busy.card2 ? '拉取中...' : '拉取卡 2' }}
              </button>
            </span>
          </div>
          <template v-for="slot in [1, 2]" :key="slot">
            <p v-if="cardError[slot]" class="detail-error" role="alert">卡 {{ slot }}：{{ cardError[slot] }}</p>
            <div v-else-if="cardData[slot] !== null" class="detail-grid">
              <div v-for="[k, v] in kvEntries(cardData[slot])" :key="slot + '-' + k" class="detail-item">
                <span class="detail-label">卡{{ slot }} · {{ k }}</span><span class="mono break-all">{{ v }}</span>
              </div>
            </div>
          </template>
          <p v-if="cardData[1] === null && cardData[2] === null && !cardError[1] && !cardError[2]" class="detail-hint">
            未拉取。ICCID/IMSI 由后端脱敏后展示。
          </p>
        </section>

        <!-- Top5：http-log 只读查看（switch/count/index 逐条，无清空按钮） -->
        <section class="detail-section">
          <div class="detail-section-head">
            <h4>HTTP 日志（只读）</h4>
            <button class="btn-cancel btn-sm" :disabled="busy.logMeta" @click="loadLogMeta">
              {{ busy.logMeta ? '拉取中...' : '查开关/条数' }}
            </button>
          </div>
          <div v-if="logSwitch !== null || logCount !== null" class="detail-grid">
            <div v-if="logSwitch !== null" class="detail-item">
              <span class="detail-label">日志开关</span><span class="mono break-all">{{ formatValue(logSwitch) }}</span>
            </div>
            <div v-if="logCount !== null" class="detail-item">
              <span class="detail-label">日志条数</span><span class="mono break-all">{{ formatValue(logCount) }}</span>
            </div>
          </div>
          <div class="log-index-row">
            <label class="detail-hint" for="http-log-index">index（从 0 开始，后端默认 err 类）</label>
            <input
              id="http-log-index"
              v-model.number="logIndex"
              class="form-input log-index-input"
              type="number"
              min="0"
              step="1"
              @keyup.enter="loadLogEntry()"
            />
            <button class="btn-cancel btn-sm" :disabled="busy.logEntry || logIndex <= 0" @click="loadLogEntry(logIndex - 1)">上一条</button>
            <button class="btn-cancel btn-sm" :disabled="busy.logEntry" @click="loadLogEntry()">
              {{ busy.logEntry ? '拉取中...' : '查看该条' }}
            </button>
            <button class="btn-cancel btn-sm" :disabled="busy.logEntry" @click="loadLogEntry(logIndex + 1)">下一条</button>
          </div>
          <p v-if="logError" class="detail-error" role="alert">{{ logError }}</p>
          <pre v-else-if="logEntry !== null" class="log-entry">{{ formatValue(logEntry) }}</pre>
          <p v-else class="detail-hint">未拉取条目。日志内容由后端脱敏后展示。</p>
        </section>
        </details>
      </div>
      <div class="modal-footer">
        <button class="btn-cancel" @click="emit('close')">关闭</button>
      </div>
    </div>
  </div>
</template>

<script setup>
import { computed, onBeforeUnmount, onMounted } from 'vue'
import { useDetail, wifiSsid, isCurrentWifi } from '../composables/useDetail'
import { useDialogStore } from '../stores/dialog'
import { detailFields } from '../utils/v511'

const props = defineProps({
  detail: { type: Object, required: true },
  loading: { type: Boolean, default: false }
})

const emit = defineEmits(['close', 'save', 'update-sim1', 'update-sim2'])

const {
  statData, statNote, statError,
  cardData, cardError,
  logSwitch, logCount, logEntry, logIndex, logError,
  busy,
  refreshWifi, deleteWifiAction,
  restartDeviceAction, restartSlotAction, pingAction,
  loadStat, loadCard, loadLogMeta, loadLogEntry
} = useDetail()

const dialogStore = useDialogStore()

const device = computed(() => props.detail.device || {})
const fields = computed(() => detailFields(props.detail))
// current_wifi 可能在详情顶层，合并后供当前热点判定。
const deviceForWifi = computed(() => ({
  ...device.value,
  current_wifi: props.detail.current_wifi || device.value.current_wifi
}))
const wifiItems = computed(() => (Array.isArray(props.detail.wifilist) ? props.detail.wifilist : []))

const lastSeenSourceText = computed(() => ({ heartbeat: '推送心跳', probe: '主动探活', scan: '扫描发现', identity_conflict: '设备身份冲突' }[device.value.lastSeenSource] || '-'))
const lastHeartbeatText = computed(() => {
  const ts = Number(device.value.lastHeartbeatTs)
  return ts ? new Date(ts * 1000).toLocaleString('zh-CN', { hour12: false }) : '-'
})
const lastSeenText = computed(() => {
  const ts = Number(device.value.lastSeen)
  if (!ts) return '-'
  return new Date(ts * 1000).toLocaleString('zh-CN', { hour12: false })
})

// signal 口径以设备为准：0-100 按百分比强弱着色，负数按 dBm 展示，
// 非数字原样展示，不编造单位。
function signalColor(signal) {
  const v = Number(signal)
  if (!Number.isFinite(v)) return 'var(--text-secondary)'
  if (v < 0) return v >= -60 ? 'var(--success)' : v >= -75 ? 'var(--warning)' : 'var(--danger)'
  if (v >= 60) return 'var(--success)'
  if (v >= 30) return 'var(--warning)'
  return 'var(--danger)'
}

function signalLabel(signal) {
  if (signal === '-' || signal === '' || signal === null || signal === undefined) return '-'
  const v = Number(signal)
  if (!Number.isFinite(v)) return String(signal)
  if (v < 0) return `${v} dBm`
  if (v > 100) return String(signal)
  if (v >= 60) return `${v}% (强)`
  if (v >= 30) return `${v}% (中)`
  return `${v}% (弱)`
}

// WiFi 列表项附加字段（密码类字段后端已打码，此处不展示，避免噪音）
function wifiExtra(item) {
  if (!item || typeof item !== 'object') return ''
  const skip = new Set(['ssid', 'SSID', 'name', 'wifiName', 'pwd', 'password', 'passwd', 'pass'])
  return Object.entries(item)
    .filter(([k, v]) => !skip.has(k) && v !== '' && v !== null && v !== undefined)
    .map(([k, v]) => `${k}: ${formatValue(v)}`)
    .join(' · ')
}

function formatValue(v) {
  if (v === null || v === undefined) return '-'
  if (typeof v === 'object') {
    try {
      return JSON.stringify(v, null, 2)
    } catch {
      return String(v)
    }
  }
  return String(v)
}

// stat/card 字段集以设备应答为准，通用键值展示（脱敏值原样）
function kvEntries(value) {
  if (value === null || value === undefined) return []
  if (typeof value !== 'object' || Array.isArray(value)) {
    return [['值', formatValue(value)]]
  }
  const entries = Object.entries(value)
  if (!entries.length) return [['值', '（空）']]
  return entries.map(([k, v]) => [k, formatValue(v)])
}

// Esc 关闭详情；确认/输入弹窗打开时 Esc 归该弹窗，不连带关详情
function onKeydown(e) {
  if (e.defaultPrevented || e.key !== 'Escape') return
  if (dialogStore.confirmState || dialogStore.promptState) return
  emit('close')
}

onMounted(() => window.addEventListener('keydown', onKeydown))
onBeforeUnmount(() => window.removeEventListener('keydown', onKeydown))
</script>

<style scoped>
.detail-section {
  border-top: 1px solid var(--border);
  padding-top: 16px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.detail-section-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
}
.detail-section-head h4 { font-size: 14px; font-weight: 600; margin: 0; }
.detail-actions { display: flex; gap: 8px; flex-wrap: wrap; }
.detail-error { color: var(--danger); font-size: 13px; margin: 0; line-height: 1.6; }
.detail-hint { color: var(--text-muted); font-size: 12px; margin: 0; line-height: 1.6; }
.danger-text { color: var(--danger); }
.wifi-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 8px; }
.wifi-item {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 12px;
  background: var(--bg-input);
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
}
.wifi-ssid { font-weight: 500; display: flex; align-items: center; gap: 8px; }
.wifi-item .btn-sm { margin-left: auto; flex-shrink: 0; }
.break-all { word-break: break-all; white-space: pre-wrap; }
.log-index-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.log-index-input { width: 110px; }
.log-entry {
  margin: 0;
  padding: 12px;
  background: var(--bg-input);
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  font-size: 12px;
  line-height: 1.6;
  white-space: pre-wrap;
  word-break: break-all;
  max-height: 280px;
  overflow-y: auto;
}
</style>
