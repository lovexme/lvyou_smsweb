<script setup>
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { api } from '../api/client'
import { useDevicesStore, useScanStore } from '../stores'
import {
  canAutoSelect, parseTarget, previousRange, scanHints, scanPayload, scanReasons,
  scanSummary, validateScan
} from '../utils/scanTarget'

const scan = useScanStore()
const devices = useDevicesStore()
const box = ref(null)
const form = reactive({ input: '', automatic: false, port: 80, timeout: 600, user: '', password: '' })
const loading = ref(true)
const declared = ref('')
const network = ref(null)
const readFailed = ref(false)
const mode = computed(() => ({
  likely_host: '可能是 Host',
  likely_bridge: '可能是 Bridge'
})[network.value?.mode] || '网络模式待确认')
const autoEnabled = computed(() => !loading.value && !readFailed.value && canAutoSelect(network.value))
const target = computed(() => parseTarget(form.automatic ? network.value?.automatic : form.input))
const customLogin = computed(() => !form.automatic && target.value?.single)
const previous = previousRange() || scan.scanStatus?.cidr
const suggestions = computed(() => scanHints(
  devices.devices, window.location.hostname, network.value?.choices, previous
))
const lastResult = computed(() => ['done', 'cancelled', 'error'].includes(scan.scanStatus?.status)
  ? scan.scanStatus : null)
const error = computed(() => validateScan(form))
const canSubmit = computed(() => !scan.scanning && !error.value && (!form.automatic || autoEnabled.value))

onMounted(async () => {
  box.value.showModal()
  try {
    const { data } = await api.get('/api/deployment', { timeout: 5000 })
    if (['host', 'bridge'].includes(data?.networkMode)) declared.value = data.networkMode
    readFailed.value = data?.ok !== true
    network.value = data?.network || null
  } catch {
    readFailed.value = true
  } finally {
    loading.value = false
  }
})

// Bind any typed credentials to exactly one endpoint. Changing even between
// two individual devices requires re-entry.
function clearLogin() {
  form.user = ''
  form.password = ''
}
watch(() => [form.input, form.automatic, form.port], clearLogin, { flush: 'sync' })

function submit() {
  if (!scan.choosing || !canSubmit.value) return
  scan.choosing = false
  scan.start(() => scanPayload(form, network.value))
  clearLogin()
}
</script>

<template>
  <dialog ref="box" class="modal target" aria-labelledby="scan-title" @close="scan.choosing = false"
    @keydown.stop @keydown.esc.prevent="box.close()">
    <form novalidate autocomplete="off" @submit.prevent="submit">
      <div class="modal-header">
        <h3 id="scan-title">选择扫描范围</h3>
        <button type="button" class="modal-close" aria-label="关闭" @click="box.close()">×</button>
      </div>
      <div class="modal-body">
        <div class="network">
          <p class="network-title" role="status">
            <strong>{{ loading ? '正在识别内网…' : mode }}</strong>
            <span v-if="!loading">部署声明 <b>{{ declared || '未声明' }}</b></span>
          </p>
          <p v-if="network?.warning">{{ network.warning }}</p>
          <p v-else-if="!loading && !autoEnabled">未识别到可用内网，请手动填写板子 IP 或所在网段。</p>
          <p v-else-if="!loading && network?.mode !== 'likely_host'">
            桥接模式可能只看到容器网段。请在 NAS 核对网络模式，可先填一台板子的 IP。
          </p>
        </div>

        <label class="check" :class="{ unavailable: !autoEnabled }">
          <input v-model="form.automatic" type="checkbox" :disabled="!autoEnabled" />
          服务端自动选择网段
          <span v-if="network?.automatic" class="mono">{{ network.automatic }}</span>
        </label>
        <template v-if="!form.automatic">
          <label class="field" for="board-target">
            设备 IP 或私有 IPv4 网段
            <input id="board-target" v-model="form.input" class="form-input" placeholder="如 192.168.31.25 或 192.168.31.0/24"
              maxlength="32" autocomplete="off" autocapitalize="off" spellcheck="false" />
          </label>
          <div v-if="suggestions.length" class="suggestions">
            <button v-for="item in suggestions" :key="item.cidr" type="button"
              :class="{ picked: target?.cidr === item.cidr }" @click="form.input = item.cidr">
              {{ item.source }} · {{ item.cidr }}
            </button>
          </div>
          <p v-if="suggestions.some(item => ['已有设备', '面板地址'].includes(item.source))" class="hint">
            从设备或面板地址推测的 /24 请核对掩码后使用。
          </p>
        </template>

        <details class="advanced">
          <summary>高级设置<span>端口、超时、设备账号</span></summary>
          <div class="fields">
            <label class="field">设备端口
              <input v-model.number="form.port" class="form-input" type="number" inputmode="numeric" min="1" max="65535" />
            </label>
            <label class="field">连接超时（毫秒）
              <input v-model.number="form.timeout" class="form-input" type="number" inputmode="numeric" min="50" max="2000" />
            </label>
          </div>
          <template v-if="customLogin">
            <div class="fields">
              <label class="field">设备账号
                <input v-model="form.user" class="form-input" maxlength="64" placeholder="默认账号"
                  autocapitalize="off" spellcheck="false" autocomplete="off" />
              </label>
              <label class="field">设备密码
                <input v-model="form.password" class="form-input" type="password" maxlength="256"
                  placeholder="默认密码" autocomplete="new-password" />
              </label>
            </div>
            <p class="hint">留空使用设备默认登录信息。请在可信网络填写，验证通过后由服务端随设备保存。修改 IP 或端口会清空此处输入。</p>
          </template>
          <p v-else class="hint">扫描网段时使用设备默认登录信息。需自定义账号和密码，请手动填写单台板子的 IP。</p>
        </details>

        <p v-if="error && (form.input.trim() || form.automatic)" class="invalid" role="alert">{{ error }}</p>
        <p v-else-if="target" class="hint">本次扫描 <strong>{{ target.cidr }}</strong>，共 {{ target.total }} 个地址。验证通过的设备会加入列表。</p>
        <p v-else class="hint">仅扫描你管理的 IPv4 内网，单次最多 1024 个地址。验证通过的设备会加入列表。</p>

        <details v-if="lastResult" class="last">
          <summary>上次结果<span>{{ lastResult.cidr }}</span></summary>
          <p>{{ scanSummary(lastResult) }}</p>
          <p v-if="scanReasons(lastResult)">{{ scanReasons(lastResult) }}</p>
          <p v-if="lastResult.failure_reasons?.auth_failed">认证失败时请指定单台 IP，在高级设置中填写设备账号和密码。</p>
        </details>
      </div>
      <div class="modal-footer">
        <button type="button" class="btn-cancel" @click="box.close()">取消</button>
        <button type="submit" class="btn-confirm" :disabled="!canSubmit">开始扫描</button>
      </div>
    </form>
  </dialog>
</template>

<style scoped>
.target { margin: auto; color: var(--text-primary); width: min(94vw, 480px); max-width: 480px; overflow-wrap: anywhere; }
.target::backdrop { background: rgb(0 0 0 / 60%); backdrop-filter: blur(3px); }
form { display: flex; flex-direction: column; max-height: min(90vh, 90dvh); }
.modal-body { overflow: auto; overscroll-behavior: contain; font-size: 14px; }
.modal-body > * { flex-shrink: 0; }
.modal-footer, .modal-header { flex-shrink: 0; }
.hint, .network, .last p, .invalid, summary span { font-size: 13px; color: var(--text-secondary); line-height: 1.55; }
.network { background: var(--bg-surface); border-radius: var(--radius-md); padding: 10px 12px; }
.network-title, .check, .suggestions { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 10px; }
.network-title { justify-content: space-between; }
strong { color: var(--text-primary); }
p + p, details .hint, details p { margin-top: 6px; }
.check, summary { cursor: pointer; padding: 6px 0; }
.check input { width: 17px; height: 17px; accent-color: var(--primary); }
.check .mono { color: var(--text-secondary); font-size: 13px; }
.unavailable { color: var(--text-secondary); cursor: default; }
.fields { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px; margin-top: 10px; }
.field { display: grid; gap: 6px; min-width: 0; }
.field input { min-width: 0; }
.suggestions { overflow: auto; max-height: 128px; }
.suggestions button { cursor: pointer; background: var(--bg-surface); color: var(--text-primary); border: 1px solid var(--border-light); padding: 8px 10px; border-radius: var(--radius-sm); }
.suggestions button:hover, .suggestions button.picked { background: var(--primary-glow); border-color: var(--primary); }
details { border-top: 1px solid var(--border-light); padding-top: 7px; }
summary span { margin-left: 12px; }
.invalid { color: var(--danger); }
@media (max-width: 480px) {
  .form-input { font-size: 16px; padding: 10px; }
  .modal-body { gap: 10px; }
}
</style>
