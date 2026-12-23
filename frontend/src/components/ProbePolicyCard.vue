<template>
  <div class="probe-card">
    <p v-if="loading" class="setting-desc" role="status">正在读取探活设置…</p>
    <template v-else-if="policy">
      <p class="setting-desc">
        当前探活{{ describe(policy.effective_interval_seconds) }}，在线判定窗口 {{ describe(policy.offline_window_seconds, true) }}。
      </p>
      <form class="form-grid probe-form" @submit.prevent="save">
        <label for="probe-interval" class="setting-label">后台探活间隔</label>
        <select id="probe-interval" v-model="mode" class="form-select" :disabled="saving" aria-describedby="probe-help">
          <option value="deployment">跟随部署配置（{{ describe(policy.configured_interval_seconds) }}）</option>
          <option v-for="minute in presets" :key="minute" :value="String(minute)">每 {{ minute }} 分钟</option>
          <option value="custom" :disabled="!canCustomize && mode !== 'custom'">自定义</option>
          <option value="off">关闭后台探活</option>
        </select>
        <template v-if="mode === 'custom'">
          <label for="probe-custom" class="setting-label">
            自定义分钟数<span v-if="canCustomize">（{{ minMinutes }}–{{ maxMinutes }}）</span>
          </label>
          <input id="probe-custom" v-model.number="customMinutes" class="form-input" type="number" :min="minMinutes"
            :max="maxMinutes" step="1" :disabled="saving" aria-describedby="probe-help" />
        </template>
        <p id="probe-help" class="setting-desc">
          每轮最多同时探测 {{ policy.max_parallel }} 台。近期在线的设备如遇连接超时，重试失败后会安排一次复查。
        </p>
        <p v-if="estimate !== null" class="setting-desc">
          按{{ dirty ? '所选' : '当前' }}间隔估算，{{ policy.device_count }} 台设备每小时约 {{ estimate }} 次基础探活，不含重试和复查。
        </p>
        <p v-if="warning" class="setting-desc probe-warning" role="status">{{ warning }}</p>
        <div>
          <button class="btn-confirm" type="submit" :disabled="!request || saving || refreshing || !dirty">
            {{ saving ? '保存中…' : '保存' }}
          </button>
        </div>
      </form>
      <div class="probe-summary">
        <div class="probe-head">
          <span class="setting-label">后台探活记录</span>
          <button class="btn-cancel btn-sm" type="button" :disabled="saving || refreshing" @click="refreshSummary">
            {{ refreshing ? '刷新中…' : '刷新统计' }}
          </button>
        </div>
        <div class="setting-desc" aria-live="polite">
          <p v-if="capacityWarning" class="probe-warning" role="status">{{ capacityWarning }}</p>
          <p v-if="attemptWarning">{{ attemptWarning }}<span v-if="lastRound"> 下方保留最近一轮完整统计。</span></p>
          <template v-if="lastRound">
            <p>{{ prettyTime(lastRound.finished_ts) }} 完成，耗时 {{ elapsed }}。</p>
            <p>
              已刷新 {{ lastRound.refreshed }} 台<span v-if="lastRound.recovered">（含复查恢复 {{ lastRound.recovered }} 台）</span>，未刷新 {{ lastRound.failed }} 台。
            </p>
            <p v-if="lastRound.failed">未刷新的设备仍按最近在线时间判定状态。</p>
          </template>
          <p v-else>暂无已完成的探活记录。</p>
        </div>
      </div>
    </template>
    <p v-if="message" class="setting-desc" role="status">{{ message }}</p>
    <button v-if="!policy && !loading" class="btn-cancel" type="button" @click="load">重试</button>
  </div>
</template>

<script setup>
import { computed, onMounted, ref } from 'vue'
import { prettyTime } from '../utils/format'
import { api, ensureOk, errText, unwrap } from '../api/client'
import { asProbePolicy, probeChoice, probeLoad, probeRoundRisk, PROBE_PRESET_MINUTES } from '../utils/probePolicy'

const endpoint = '/api/probe-policy'
const policy = ref(null)
const mode = ref('deployment')
const customMinutes = ref('')
const loading = ref(true)
const saving = ref(false)
const message = ref('')
const refreshing = ref(false)
const lastRound = computed(() => policy.value?.last_round)
const attemptWarning = computed(() => {
  const attempt = policy.value?.last_attempt
  if (!attempt) return ''
  const at = prettyTime(attempt.finished_ts)
  if (attempt.list_status === 'failed') return `${at} 未能读取设备列表，本轮未探测设备。`
  if (attempt.list_status === 'partial') return `${at} 未能读取完整设备列表，本轮只探测了部分设备。`
  if (attempt.storage_failed || attempt.task_failed) return `${at} 有设备状态未能保存或探活任务异常。`
  return ''
})
const capacityWarning = computed(() => {
  const risk = probeRoundRisk(policy.value)
  if (!risk) return ''
  const duration = `最近完整探活轮次耗时约 ${Math.ceil(risk.duration / 60)} 分钟。`
  const schedule = risk.overrun ? ' 已达到设定间隔；系统不会并行启动下一轮，而会在结束后等待设定间隔。' : ''
  const caution = risk.mayAppearOffline ? ' 当设备在两轮中的刷新时刻不一致时，实际刷新间隔可能超过在线窗口。建议先排查超时设备或调整设备容量，不要盲目缩短探活间隔。' : ''
  return duration + schedule + caution
})
const elapsed = computed(() => {
  const ms = lastRound.value?.duration_ms
  return ms < 1000 ? `${ms} 毫秒` : `${(ms / 1000).toFixed(1)} 秒`
})

const minMinutes = computed(() => Math.ceil((policy.value?.minimum_interval_seconds ?? 300) / 60))
const maxMinutes = computed(() => Math.floor(((policy.value?.offline_window_seconds ?? 0) - 1) / 60))
const canCustomize = computed(() => maxMinutes.value >= minMinutes.value)
const presets = computed(() => PROBE_PRESET_MINUTES.filter(n => n >= minMinutes.value && n <= maxMinutes.value))
const request = computed(() => asProbePolicy(mode.value, customMinutes.value, policy.value))
const chosenSeconds = computed(() => request.value?.mode === 'deployment'
  ? policy.value.configured_interval_seconds : request.value?.interval_seconds)
const dirty = computed(() => {
  if (!request.value) return false
  const saved = policy.value.saved_interval_seconds
  return request.value.mode === 'deployment' ? saved != null : saved !== request.value.interval_seconds
})
const estimate = computed(() => probeLoad(policy.value?.device_count, chosenSeconds.value))
const warning = computed(() => {
  if (!policy.value) return ''
  if (!request.value && mode.value === 'custom' && !canCustomize.value)
    return '当前在线窗口太短，不能从页面设置自定义间隔。可改回跟随部署，或先调整容器的在线判定窗口。'
  if (policy.value.saved_interval_seconds != null && !policy.value.override_applied && !dirty.value)
    return '已保存的间隔不再短于在线窗口，当前先使用部署配置。请选择一个有效间隔并保存。'
  if (chosenSeconds.value === 0) return '关闭后，系统只靠设备上报或手动操作刷新在线状态。'
  if (chosenSeconds.value >= policy.value.offline_window_seconds)
    return '当前部署间隔不短于在线窗口，设备可能在两次探活之间显示离线。'
  if (chosenSeconds.value * 2 >= policy.value.offline_window_seconds)
    return '整轮探活未能确认在线时，可能在下次成功前显示离线。'
  return ''
})

function describe(seconds, window = false) {
  if (seconds === 0) return '关闭'
  const duration = seconds % 60 === 0 ? `${seconds / 60} 分钟` : `${seconds} 秒`
  return window ? duration : `每 ${duration}`
}

function apply(data) {
  policy.value = data
  const choice = probeChoice(data)
  mode.value = choice.mode
  customMinutes.value = choice.customMinutes
}

async function load() {
  loading.value = true
  message.value = ''
  try {
    apply(ensureOk(unwrap(await api.get(endpoint)), '读取探活设置失败'))
  } catch (e) {
    message.value = errText(e, '读取探活设置失败')
  } finally {
    loading.value = false
  }
}

async function refreshSummary() {
  if (saving.value || refreshing.value) return
  refreshing.value = true
  message.value = ''
  try {
    const data = ensureOk(unwrap(await api.get(endpoint)), '读取探活统计失败')
    // Preserve unsaved interval edits. This action never contacts devices.
    policy.value.last_attempt = data.last_attempt
    policy.value.last_round = data.last_round
    policy.value.device_count = data.device_count
  } catch (e) {
    message.value = errText(e, '刷新统计失败，已保留上次结果')
  } finally {
    refreshing.value = false
  }
}

async function save() {
  if (!request.value || saving.value || refreshing.value || !dirty.value) return
  saving.value = true
  message.value = ''
  try {
    apply(ensureOk(unwrap(await api.post(endpoint, request.value)), '保存探活设置失败'))
    message.value = '已保存，无需重启。若当前正在探活，本轮结束后按新设置执行。'
  } catch (e) {
    message.value = errText(e, '保存探活设置失败')
  } finally {
    saving.value = false
  }
}

onMounted(load)
</script>

<style scoped>
.probe-card { display: grid; min-width: 0; gap: 12px; }
.probe-form { grid-template-columns: minmax(0, 1fr); gap: 10px; }
.probe-form .form-select, .probe-form .form-input { width: 100%; min-width: 0; }
.probe-warning { color: var(--text-secondary); font-weight: 500; }
.probe-card > .btn-cancel { justify-self: start; }
.probe-summary { border-top: 1px solid var(--border); padding-top: 12px; }
.probe-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 6px; flex-wrap: wrap; }
.probe-form .btn-confirm { padding: 11px 18px; }
</style>
