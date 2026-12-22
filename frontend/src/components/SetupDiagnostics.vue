<script setup>
import { computed, nextTick, onUnmounted, ref, watch } from 'vue'
import AppIcon from './AppIcon.vue'
import { describeDeployment, diagnosticSummary } from '../utils/setupDiagnostics'

const props = defineProps({
  deployment: { type: Object, required: true },
  version: { type: String, default: '' },
  busy: Boolean
})
const emit = defineEmits(['refresh'])
const info = computed(() => describeDeployment(props.deployment))
const network = computed(() => props.deployment.network ?? {})
const checks = computed(() => props.deployment.checks ?? {})
const choices = computed(() => network.value.choices ?? [])
const interfaces = computed(() => network.value.interfaces ?? [])
const hideVirtual = ref(false)
const visibleInterfaces = computed(() =>
  interfaces.value.filter(nic => !hideVirtual.value || nic.virtual !== true)
)
const automaticSource = computed(() =>
  choices.value.find(choice => choice.cidr === network.value.automatic)?.source
)
const issues = computed(() => {
  const list = []
  if (checks.value.dbWritable === false) list.push('数据库写入检查未通过，请核对数据目录权限与剩余空间。')
  if (checks.value.directoryWritable === false) list.push('数据目录的临时文件探测未通过，请核对目录权限及清理策略。')
  if (checks.value.mount === 'unconfirmed') list.push('未确认数据目录挂载。更新前请核对原数据卷并独立备份。')
  if (info.value.mismatch) list.push('网卡推测与声明不一致，请核对 NAS 上的容器网络设置。')
  if (network.value.warning) list.push(network.value.warning)
  if (network.value.automatic === null) {
    list.push(choices.value.length
      ? '在「设备 → 扫描」选择设备所在的网段。'
      : '在「设备 → 扫描」先填一台设备的内网 IPv4，确认可达后再指定网段。')
  }
  return list
})
const status = computed(() => {
  if (checks.value.dbWritable === false) return { tone: 'failure', title: '请先修复存储问题' }
  if (issues.value.length) return { tone: 'warning', title: '部署有待核对的项目' }
  if (!network.value.automatic || checks.value.dbWritable !== true ||
    (props.deployment.container && checks.value.mount !== 'detected')) {
    return { tone: 'neutral', title: '部分检测结果未知' }
  }
  return { tone: 'success', title: '数据库可写，扫描范围已选定' }
})

const summaryText = computed(() => diagnosticSummary(props.deployment, props.version))
const manualCopy = ref(null)
const copyState = ref('')
let copySeq = 0
let timer
function clearCopy() {
  copySeq++
  clearTimeout(timer)
  copyState.value = ''
}
watch(() => [props.deployment, props.version], clearCopy)
onUnmounted(clearCopy)
async function copySummary() {
  clearCopy()
  const seq = copySeq
  copyState.value = 'pending'
  try {
    await navigator.clipboard.writeText(summaryText.value)
  } catch {
    // NAS 常使用 HTTP。剪贴板不可用或用户拒绝授权时，显示可手动复制的脱敏文本。
    if (seq !== copySeq) return
    copyState.value = 'manual'
    await nextTick()
    if (seq === copySeq) manualCopy.value?.select()
    return
  }
  if (seq !== copySeq) return
  copyState.value = 'done'
  timer = setTimeout(clearCopy, 3000)
}
</script>

<template>
  <section class="diagnostics" aria-label="部署诊断" :aria-busy="busy">
    <div class="panel banner" :class="status.tone">
      <div class="banner-row">
        <div class="status" role="status">
          <span class="status-icon">
            <AppIcon v-if="status.tone === 'success'" name="online" />
            <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"
              stroke-linecap="round" aria-hidden="true" width="20" height="20">
              <circle cx="12" cy="12" r="9.5"/><path d="M12 7v6m0 4v-.2"/>
            </svg>
          </span>
          <strong>{{ status.title }}</strong>
        </div>
        <div class="actions">
          <button type="button" :disabled="busy" @click="emit('refresh')">
            <AppIcon name="refresh" :size="16" />{{ busy ? '检测中…' : '重新检测' }}
          </button>
          <button type="button" :disabled="busy || copyState === 'pending'" title="隐藏 IP 地址和网卡名后复制"
            @click="copySummary">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true" width="16" height="16">
              <rect x="8" y="8" width="13" height="13" rx="3"/><path d="M15 5a2 2 0 0 0-2-2H6a3 3 0 0 0-3 3v7a2 2 0 0 0 2 2"/>
            </svg>
            <span aria-live="polite">{{ copyState === 'done' ? '已脱敏复制' : '复制摘要' }}</span>
          </button>
        </div>
      </div>
      <ul v-if="issues.length" class="issues">
        <li v-for="issue in issues" :key="issue">{{ issue }}</li>
      </ul>
      <template v-if="copyState === 'manual'">
        <p role="status">浏览器未能自动复制。请手动复制以下摘要，地址和网卡名已隐藏。</p>
        <textarea ref="manualCopy" readonly aria-label="脱敏诊断摘要" rows="6" :value="summaryText" @click="$event.target.select()" />
      </template>
    </div>
    <div class="panel">
      <div class="heading">
        <AppIcon name="operations" :size="18" /><strong>运行环境与网络</strong>
        <span v-if="deployment.arch" class="tag">{{ deployment.arch }}</span>
      </div>
      <dl class="metrics">
        <div><dt>运行环境</dt><dd>{{ info.environment }}</dd></div>
        <div><dt>服务监听端口</dt><dd>{{ info.port }}</dd></div>
        <div>
          <dt>{{ automaticSource === 'BMSCANCIDR' ? '指定扫描范围' : '自动扫描范围' }}</dt>
          <dd :class="{ accent: network.automatic }">{{ info.scan }}</dd>
        </div>
        <template v-if="deployment.container">
          <div><dt>容器网络声明</dt><dd>{{ info.declared }}</dd></div>
          <div><dt>网卡推测</dt><dd>{{ info.inferred }}</dd></div>
        </template>
        <template v-else>
          <div><dt>面板 IPv6 监听</dt><dd>{{ info.ipv6 }}</dd></div>
          <div><dt>数据库写入</dt><dd>{{ info.db }}</dd></div>
        </template>
        <div><dt>已运行</dt><dd>{{ info.uptime }}</dd></div>
      </dl>
      <p v-if="deployment.container" class="hint">实际网络模式以容器管理面板为准。设备扫描仅支持 IPv4。</p>
    </div>
    <details class="panel">
      <summary>
        <AppIcon name="scan" :size="18" />IPv4 网卡与候选网段
        <span v-if="Array.isArray(network.choices)" class="tag">{{ choices.length }} 个候选</span>
      </summary>
      <div class="content">
        <ul v-if="choices.length" class="choices">
          <li v-for="choice in choices" :key="choice.cidr">
            <code>{{ choice.cidr }}</code>
            {{ choice.source === 'BMSCANCIDR' ? '部署时指定' : choice.source }}
            <span v-if="choice.cidr === network.automatic" class="accent">已选定</span>
          </li>
        </ul>
        <p v-else>{{ Array.isArray(network.choices) ? '暂无可用的候选网段。' : '暂无网段检测信息。' }}</p>
        <label v-if="interfaces.length" class="filter">
          <input type="checkbox" v-model="hideVirtual" />隐藏虚拟接口
        </label>
        <ul v-if="visibleInterfaces.length" class="rows">
          <li v-for="nic in visibleInterfaces" :key="[nic.name, nic.address, nic.cidr].join('/')">
            <b>{{ nic.name }}<span v-if="nic.virtual"> · 虚拟接口</span></b>
            <code>{{ nic.address }} · {{ nic.cidr }}</code>
          </li>
        </ul>
        <p v-else-if="interfaces.length">当前筛选下没有可显示的网卡。</p>
      </div>
    </details>
    <details class="panel">
      <summary><AppIcon name="devices" :size="18" />存储、监听与回调检查</summary>
      <div class="content">
        <ul class="rows">
          <li><b>数据库写入检查</b>{{ info.db }}</li>
          <li><b>目录临时文件探测</b>{{ info.directory }}</li>
          <li>
            <b>数据目录</b>{{ info.mount }}
            <p v-if="checks.mount === 'detected'">更新前仍需核对原卷和备份。</p>
          </li>
          <li><b>数据库启动策略</b>{{ info.requireDb }}</li>
          <li><b>升级备份</b>{{ info.backup }}<span v-if="checks.upgradeBackup === false">（新装时正常）</span></li>
          <li><b>面板 IPv6 监听</b>{{ info.ipv6 }}<span v-if="!deployment.container">设备扫描仅支持 IPv4。</span></li>
          <li>
            <b>设备回调</b>未测试设备回连
            <p v-if="checks.callbackHint">{{ checks.callbackHint }}</p>
            <p v-if="deployment.container">Host 使用服务监听端口，Bridge 使用宿主机映射端口。</p>
          </li>
        </ul>
      </div>
    </details>
  </section>
</template>

<style scoped>
.diagnostics {
  --blue: #95bfff;
  --green: #4ade80;
  --amber: #fbbf24;
  --red: #ff9999;
  --edge: #303c54;
  --pad: 18px;
  container-type: inline-size;
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 14px;
  min-width: 0;
  font-size: 13px;
  line-height: 1.55;
  overflow-wrap: anywhere;
  color: var(--text-primary);
}
.light-theme .diagnostics {
  --blue: #225cc7;
  --green: #08764e;
  --amber: #995c0b;
  --red: #ba283b;
  --edge: #dce4ef;
}
.panel {
  min-width: 0;
  background: var(--bg-card);
  border: 1px solid var(--edge);
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-sm);
}
.banner { padding: 16px var(--pad); border-left: 4px solid var(--tone); }
.success { --tone: var(--green); --soft: var(--success-glow); }
.failure { --tone: var(--red); --soft: var(--danger-glow); }
.warning { --tone: var(--amber); --soft: var(--warning-glow); }
.neutral { --tone: var(--blue); --soft: var(--primary-glow); }
.banner-row, .status, .actions, .heading, summary { display: flex; align-items: center; gap: 10px; }
.banner-row { flex-wrap: wrap; justify-content: space-between; }
.status { font-size: 15px; }
.status-icon { display: grid; place-items: center; width: 38px; height: 38px; flex: none; border-radius: 11px; background: var(--soft); color: var(--tone); }
.actions { flex-wrap: wrap; gap: 8px; }
.actions button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 8px 12px;
  min-height: 38px;
  background: var(--bg-input);
  border: 1px solid var(--edge);
  border-radius: var(--radius-md);
  color: var(--text-primary);
  font-size: 13px;
  cursor: pointer;
}
.actions button:hover:not(:disabled) { border-color: var(--blue); color: var(--blue); }
.actions button:disabled { opacity: .6; cursor: not-allowed; }
.issues { margin: 12px 0 0; padding-left: 18px; }
.issues li + li { margin-top: 5px; }
.issues li::marker { color: var(--tone); }
.banner p { margin-top: 12px; }
textarea { width: 100%; resize: vertical; margin-top: 6px; padding: 10px; background: var(--bg-input); color: var(--text-primary); border: 1px solid var(--edge); border-radius: 8px; }
.heading, summary { font-size: 15px; font-weight: 600; padding: 15px var(--pad); }
.heading { border-bottom: 1px solid var(--edge); }
.accent, .heading svg, summary svg { color: var(--blue); }
.heading svg, summary svg { flex: none; }
.tag { padding: 3px 9px; margin-left: auto; border-radius: 8px; font-size: 12px; font-weight: 500; color: var(--blue); background: var(--bg-input); }
.metrics { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 10px; padding: var(--pad); }
.metrics div { background: var(--bg-input); padding: 13px; border-radius: var(--radius-md); min-width: 0; }
dt, .hint, .rows p, .rows b span { color: var(--text-secondary); }
dt { font-size: 12px; }
dd { margin-top: 5px; font-size: 15px; font-weight: 600; font-variant-numeric: tabular-nums; }
.hint { padding: 0 var(--pad) 15px; margin-top: -4px; }
summary { cursor: pointer; list-style: none; border-radius: var(--radius-lg); }
summary::-webkit-details-marker { display: none; }
summary::after { content: ''; width: 7px; height: 7px; flex: none; margin: 0 4px 3px auto; border: solid var(--text-secondary); border-width: 0 1.6px 1.6px 0; transform: rotate(45deg); }
summary:has(.tag)::after { margin-left: 3px; }
details[open] summary::after { transform: rotate(225deg); margin-top: 4px; }
summary:hover { color: var(--blue); }
.content { border-top: 1px solid var(--edge); padding: 12px var(--pad); }
.content ul { list-style: none; }
.choices { display: flex; flex-wrap: wrap; gap: 8px; }
.choices li { padding: 6px 10px; background: var(--bg-input); border-radius: 8px; }
.choices code { font-weight: 600; }
.filter { display: inline-flex; align-items: center; gap: 6px; min-height: 44px; cursor: pointer; }
.filter input { width: 16px; height: 16px; accent-color: var(--primary-dark); }
.rows li { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 12px; padding: 9px 0; }
.rows li + li { border-top: 1px solid var(--edge); }
.rows b { flex: 0 1 165px; font-weight: 600; }
.rows p { flex: 1 0 100%; font-size: 12px; }
@container (max-width: 590px) {
  .panel { --pad: 14px; }
  .actions { width: 100%; }
  .actions button { flex: 1 1 auto; min-height: 44px; padding: 8px; }
  .metrics { grid-template-columns: repeat(2, minmax(0,1fr)); gap: 8px; }
  .metrics div { padding: 10px; }
  dd { font-size: 14px; }
  .heading, summary { font-size: 14px; gap: 7px; }
  .tag { padding: 2px 6px; font-size: 11px; }
  .rows b { flex-basis: 100%; }
}
@container (max-width: 325px) {
  .panel { --pad: 11px; }
  .status { font-size: 14px; }
  .status-icon { width: 32px; height: 32px; }
  .metrics div { padding: 8px; }
  dd { font-size: 13px; }
  .heading, summary { flex-wrap: wrap; }
  summary .tag { display: none; }
  summary:has(.tag)::after { margin-left: auto; }
}
</style>
