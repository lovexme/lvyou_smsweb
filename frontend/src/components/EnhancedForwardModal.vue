<template>
  <div class="modal-overlay" @click.self="close">
    <div class="modal modal-lg" v-modal-focus role="dialog" aria-modal="true" aria-label="增强转发配置">
      <div class="modal-header">
        <h3>增强转发配置（{{ deviceIds.length }} 台）</h3>
        <button type="button" class="modal-close" aria-label="关闭" :disabled="busy" @click="close">×</button>
      </div>
      <div class="modal-body">
        <div class="tab-bar" role="group" aria-label="转发模式">
          <button class="tab-btn" :disabled="busy" @click="emit('basic')">基础转发</button>
          <button class="tab-btn active" aria-pressed="true">增强转发</button>
        </div>
        <p class="modal-hint">
          切回基础转发会清除本次增强配置草稿。增强转发按方式（Bark/SMTP/Webhook 等）下发完整转发配置，与普通「转发」
          （仅基础 forwardUrl/notifyUrl）互斥：下发后设备以所选方式为准。
          先预览确认设备集，再执行；表单变更后预览失效。密钥字段不回显、不保存。
        </p>
        <label class="ef-label" for="ef-method">转发方式</label>
        <select
          id="ef-method"
          v-model="method"
          class="form-input"
          :disabled="busy"
          @change="markStale"
        >
          <option v-for="m in FORWARD_METHODS" :key="m.value" :value="m.value">
            {{ m.label }}
          </option>
        </select>

        <div v-for="field in fields" :key="field.key" class="ef-field">
          <label class="ef-label" :for="`ef-${field.key}`">
            {{ field.label }}<span class="ef-key">（{{ field.key }}）</span>
          </label>
          <input
            :id="`ef-${field.key}`"
            v-model="form[field.key]"
            class="form-input"
            :type="field.type === 'password' ? 'password' : 'text'"
            :inputmode="field.inputmode || (field.type === 'url' ? 'url' : undefined)"
            :placeholder="field.type === 'url' ? 'http/https 地址，留空清空' : '留空清空'"
            autocomplete="off"
            :disabled="busy"
            @input="markStale"
          />
          <p v-if="fieldErrors[field.key]" class="ef-error" role="alert">
            {{ fieldErrors[field.key] }}
          </p>
        </div>
        <p v-if="method === '0'" class="modal-hint">
          方式 0 将关闭所选设备的转发（不下发其它字段）。
        </p>

        <p v-if="errorText" class="ef-error" role="alert">{{ errorText }}</p>
        <p v-if="previewStale && preview" class="modal-hint ef-stale" role="status">
          表单已变更，当前预览已失效，请重新预览。
        </p>

        <div v-if="preview && !results.length" class="preview-section">
          <h4>预览确认（未下发）：{{ methodLabel(method) }}，共 {{ preview.count }} 台</h4>
          <div class="preview-list">
            <div v-for="d in preview.devices || []" :key="d.id" class="preview-item">
              <span class="preview-ip">{{ d.ip || ('#' + d.id) }}</span>
              <span class="preview-alias">{{ d.alias || d.devId || '' }}</span>
              <span v-if="d.missing" class="preview-status result-error">设备不存在</span>
              <span v-else class="preview-status">将下发</span>
            </div>
          </div>
          <p class="modal-hint">
            预览绑定设备身份与参数，{{ expiresText }} 前有效；确认后逐台下发，
            未确认台不计入成功。
          </p>
        </div>

        <div v-if="results.length" class="preview-section">
          <h4>执行结果：受理/确认 {{ successCount }} / 未确认 {{ unconfirmedCount }} / 失败 {{ failureCount }}</h4>
          <div class="preview-list">
            <div v-for="r in results" :key="r.id" class="preview-item">
              <span class="preview-ip">{{ r.ip || ('#' + r.id) }}</span>
              <span
                :class="[
                  'preview-status',
                  forwardResultKind(r) === 'failed' ? 'result-error' : '',
                  forwardResultKind(r) === 'unconfirmed' ? 'result-unconfirmed' : ''
                ]"
              >{{ forwardResultLabel(r) }}</span>
            </div>
          </div>
          <p class="modal-hint">失败/未确认台保留明细；重试需重新预览确认。</p>
        </div>
      </div>
      <div class="modal-footer">
        <button class="btn-cancel" :disabled="busy" @click="close">
          {{ results.length ? '关闭' : '取消' }}
        </button>
        <button class="btn-preview" :disabled="busy || !deviceIds.length" @click="doPreview">
          {{ previewing ? '预览中...' : '预览' }}
        </button>
        <button class="btn-confirm" :disabled="busy || !canExecute" @click="doExecute">
          {{ executing ? '下发中...' : canExecute ? `确认下发 ${preview.count} 台` : '先预览后执行' }}
        </button>
      </div>
    </div>
  </div>
</template>

<script setup>
import { normalizeBatchResults, validPreview } from '../utils/responseContracts'
import { computed, onUnmounted, reactive, ref } from 'vue'
import {
  FORWARD_METHODS,
  methodFields,
  methodLabel,
  validateForwardUrl,
  buildForwardPayload,
  previewEnhancedForward,
  executeEnhancedForward,
  apiErrorText
} from '../api/enhancedForward'
import { forwardResultKind, forwardResultLabel } from '../utils/v511'
import { enhancedForwardCanExecute } from '../utils/v521'
import { registerSessionReset } from '../utils/sessionReset'

const props = defineProps({
  deviceIds: { type: Array, default: () => [] },
  expectedInstances: { type: Object, default: () => ({}) }
})
const emit = defineEmits(['close', 'done', 'basic'])

const method = ref('99')
const form = reactive({})
const fieldErrors = reactive({})
const preview = ref(null)
const previewStale = ref(false)
const results = ref([])
const errorText = ref('')
const previewing = ref(false)
const executing = ref(false)
const busy = computed(() => previewing.value || executing.value)
const fields = computed(() => methodFields(method.value))
// P1-1：无预览或预览无 preview_id 时执行按钮禁用（文案「先预览
// 后执行」），doExecute 亦拦截，不发无预览执行请求。
const canExecute = computed(() =>
  enhancedForwardCanExecute({
    preview: preview.value,
    previewStale: previewStale.value,
    results: results.value
  })
)
const expiresText = computed(() => {
  const ts = preview.value && (preview.value.expires || preview.value.expires_ts)
  if (!ts) return ''
  const d = new Date(ts * 1000)
  const pad = (v) => String(v).padStart(2, '0')
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
})
const successCount = computed(
  () => results.value.filter((r) => forwardResultKind(r) === 'ok').length
)
const unconfirmedCount = computed(
  () => results.value.filter((r) => forwardResultKind(r) === 'unconfirmed').length
)
const failureCount = computed(
  () => results.value.length - successCount.value - unconfirmedCount.value
)

function markStale() {
  if (preview.value) previewStale.value = true
  results.value = []
  errorText.value = ''
}

function validate() {
  let ok = true
  for (const field of fields.value) {
    let err = ''
    if (field.type === 'url') err = validateForwardUrl(form[field.key])
    if (field.key === 'smtpPort') {
      const v = String(form[field.key] || '').trim()
      if (v && (!/^\d+$/.test(v) || Number(v) < 1 || Number(v) > 65535)) {
        err = '端口须为 1-65535'
      }
    }
    fieldErrors[field.key] = err
    if (err) ok = false
  }
  return ok
}

let _sessionSeq = 0
async function doPreview() {
  errorText.value = ''
  if (!validate()) {
    errorText.value = '请修正标红字段后再预览'
    return
  }
  previewing.value = true
  const seq = _sessionSeq
  try {
    const payload = buildForwardPayload(props.deviceIds, method.value, form)
    payload.expected_instances = { ...props.expectedInstances }
    const data = await previewEnhancedForward(payload)
    if (seq !== _sessionSeq) return
    if (!validPreview(props.deviceIds, data, data?.devices)) {
      preview.value = null
      errorText.value = '预览结果不完整或目标不符，无法执行，请重新预览'
      return
    }
    preview.value = data
    previewStale.value = false
    results.value = []
  } catch (e) {
    if (seq !== _sessionSeq) return
    preview.value = null
    errorText.value = apiErrorText(e, '预览失败')
  } finally {
    if (seq === _sessionSeq) previewing.value = false
  }
}

async function doExecute() {
  if (!canExecute.value) {
    errorText.value = '请先预览确认后再执行（无预览不可下发）'
    return
  }
  errorText.value = ''
  executing.value = true
  const seq = _sessionSeq
  try {
    const payload = buildForwardPayload(props.deviceIds, method.value, form)
    const data = await executeEnhancedForward(payload, preview.value.preview_id)
    if (seq !== _sessionSeq) return
    results.value = normalizeBatchResults(props.deviceIds, data, 'forward')
    emit('done', { ...data, ok: results.value.every(r => r.ok), results: results.value })
  } catch (e) {
    if (seq !== _sessionSeq) return
    // 409：预览过期/设备集或身份变化/参数不一致 -> 失效重预览
    if (e && e.response && e.response.status === 409) {
      previewStale.value = true
    }
    errorText.value = apiErrorText(e, '下发失败')
  } finally {
    if (seq === _sessionSeq) executing.value = false
  }
}

function close() {
  if (busy.value) return
  emit('close')
}

// P1-14：会话失效/登出清表单密钥、预览与结果（父级同时关弹窗
// 卸载本组件，双保险防明文残留）。
const _unregisterSessionReset = registerSessionReset(() => {
  _sessionSeq++
  for (const key of Object.keys(form)) form[key] = ''
  for (const key of Object.keys(fieldErrors)) fieldErrors[key] = ''
  preview.value = null
  previewStale.value = false
  results.value = []
  errorText.value = ''
  previewing.value = false
  executing.value = false
})
onUnmounted(_unregisterSessionReset)
</script>

<style scoped>
.ef-label {
  display: block;
  margin: 10px 0 4px;
  font-size: 13px;
  font-weight: 600;
}
.ef-key {
  font-weight: 400;
  opacity: 0.65;
}
.ef-error {
  color: var(--danger, #ef4444);
  margin: 4px 0 0;
  font-size: 13px;
}
.ef-stale {
  color: var(--warning, #f59e0b);
}
.result-error {
  color: var(--danger, #ef4444);
}
.result-unconfirmed {
  color: var(--warning, #f59e0b);
  font-weight: 600;
}
</style>
