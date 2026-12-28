<script setup>
import { ref } from 'vue'
import { storeToRefs } from 'pinia'

import { useDevicesStore, useDialogStore } from '../stores'
import { useConfigBatch } from '../composables/useConfigBatch'
import { loadConfigTemplates, saveConfigTemplates, addConfigTemplate, removeConfigTemplate } from '../utils/configTemplates'

const { selectedCount } = storeToRefs(useDevicesStore())
const dialogStore = useDialogStore()
const templates = ref(loadConfigTemplates())
const selectedTemplate = ref('')

function applyTemplate(name) {
  const tpl = templates.value.find(t => t.name === name)
  if (!tpl) return
  configPattern.value = tpl.pattern
  configReplacement.value = tpl.replacement
  configFlags.value = tpl.flags
}

async function saveTemplate() {
  if (!configPattern.value.trim()) return
  const name = await dialogStore.prompt({
    title: '保存配置模板',
    label: '模板名称（同名覆盖，最多 20 个，仅保存在本浏览器）',
    defaultValue: selectedTemplate.value || '',
    placeholder: '模板名称'
  })
  if (name === null) return
  const trimmed = name.trim()
  if (!trimmed) return
  templates.value = addConfigTemplate(templates.value, {
    name: trimmed, pattern: configPattern.value,
    replacement: configReplacement.value, flags: configFlags.value
  })
  saveConfigTemplates(templates.value)
  selectedTemplate.value = trimmed
}

async function deleteTemplate() {
  if (!selectedTemplate.value) return
  const ok = await dialogStore.confirm({
    title: '删除配置模板',
    message: `确认删除模板「${selectedTemplate.value}」？只影响本浏览器保存的模板。`,
    confirmText: '删除', danger: true
  })
  if (!ok) return
  templates.value = removeConfigTemplate(templates.value, selectedTemplate.value)
  saveConfigTemplates(templates.value)
  selectedTemplate.value = ''
}
const {
  configStep,
  configData,
  configPattern,
  configReplacement,
  configFlags,
  configPreviewData,
  configWriteResults,
  configExpandedIds,
  configMode,
  configBusy,
  configRevealed,
  configCanWrite,
  configPreviewStale,
  diffLines,
  closeConfigModal,
  readConfigs,
  toggleConfigExpand,
  previewConfig,
  previewCleanMessageTemplates,
  writeConfigs
} = useConfigBatch()

function rollbackText(r) {
  if (r.rollback === 'failed') return '回滚失败，需人工处理'
  if (r.rolled_back || r.rollback === 'ok') return '已回滚原配置'
  if (r.rollback === 'not_needed') return '无需回滚'
  return ''
}
</script>

<template>
  <div class="modal-overlay" @click.self="closeConfigModal">
    <div class="modal modal-xl" v-modal-focus role="dialog" aria-modal="true" aria-label="批量设备配置">
      <div class="modal-header">
        <h3>批量设备配置</h3>
        <button type="button" class="modal-close" aria-label="关闭" :disabled="configBusy" @click="closeConfigModal">×</button>
      </div>
      <div class="modal-body">
        <div v-if="configStep === 'read'" class="config-intro">
          <p class="config-info">
            先读取 {{ selectedCount }} 台设备当前配置，再用正则只替换匹配到的片段，避免覆盖每台设备不同的数据。
            读取结果默认打码（密钥不回显明文）。
          </p>
          <button class="btn-confirm full-width" @click="readConfigs()" :disabled="configBusy">
            {{ configBusy ? '读取中...' : '读取配置（打码）' }}
          </button>
          <button class="btn-preview full-width" @click="readConfigs({ reveal: true })" :disabled="configBusy">
            查看未打码配置（需强确认，记审计）
          </button>
        </div>

        <div v-if="configStep === 'edit'" class="config-flow">
          <p class="config-hint">
            当前配置{{ configRevealed ? '为未打码明文，请勿外传' : '已打码，密钥以掩码显示' }}。
            预览与写入均以预览快照为准，参数变更后需重新预览。
          </p>
          <div class="config-devices-list">
            <div v-for="c in configData" :key="c.id" class="config-device-item">
              <div class="config-device-header" role="button" tabindex="0" :aria-expanded="configExpandedIds.includes(c.id)" @click="toggleConfigExpand(c.id)" @keydown.enter.prevent="toggleConfigExpand(c.id)" @keydown.space.prevent="toggleConfigExpand(c.id)">
                <span class="mono">{{ c.ip || ('#' + c.id) }}</span>
                <span v-if="c.ok" :class="['config-status', c.redacted ? 'info' : 'warn']">
                  {{ c.redacted ? '已读取·打码' : '已读取·明文' }}
                </span>
                <span v-else class="config-status err">失败</span>
                <span class="config-expand-icon">{{ configExpandedIds.includes(c.id) ? '▼' : '▶' }}</span>
              </div>
              <div v-if="configExpandedIds.includes(c.id)" class="config-content">
                <pre v-if="c.ok" class="config-pre">{{ c.config }}</pre>
                <span v-else class="config-error">{{ c.error || '读取配置失败' }}</span>
              </div>
            </div>
          </div>
          <div class="config-regex-section">
            <p class="config-section-title">小白模式</p>
            <p class="config-hint">自动保留前面的主 JSON 配置，只替换后面的消息模板区，避免把设备配置改坏。</p>
            <button class="btn-confirm full-width" @click="previewCleanMessageTemplates" :disabled="configBusy">
              {{ configBusy ? '处理中...' : '应用简洁消息模板（推荐）' }}
            </button>
          </div>
          <div class="config-regex-section">
            <p class="config-section-title">正则替换规则</p>
            <div class="config-template-row">
              <select v-model="selectedTemplate" class="filter-select" aria-label="配置模板"
                :disabled="configBusy" @change="applyTemplate(selectedTemplate)">
                <option value="">选择已保存模板…</option>
                <option v-for="tpl in templates" :key="tpl.name" :value="tpl.name">{{ tpl.name }}</option>
              </select>
              <button type="button" class="btn-cancel" :disabled="configBusy || !configPattern.trim()" @click="saveTemplate">存为模板</button>
              <button type="button" class="btn-cancel" :disabled="configBusy || !selectedTemplate" @click="deleteTemplate">删除模板</button>
            </div>
            <textarea v-model="configPattern" class="form-textarea-full" rows="4" placeholder="正则表达式，例如：(?s)&quot;uip&quot;:\\s*\\[.*?\\]\\s*(?=,\\s*&quot;sysArgs&quot;)"></textarea>
            <textarea v-model="configReplacement" class="form-textarea-full" rows="5" placeholder="替换文本：只填写要替换进去的片段"></textarea>
            <input v-model="configFlags" class="form-input" placeholder="标志位：i 忽略大小写，m 多行，s 点号匹配换行" />
            <p class="config-hint">不要把开头主 JSON 替换成 {}。建议只匹配消息模板区或 uip 固定片段，先预览确认主 JSON 还完整。</p>
            <div class="config-btn-row">
              <button class="btn-cancel" :disabled="configBusy" @click="configStep = 'read'">上一步</button>
              <button class="btn-confirm" @click="previewConfig" :disabled="configBusy || !configPattern.trim()">
                {{ configBusy ? '处理中...' : '预览替换' }}
              </button>
            </div>
          </div>
        </div>

        <div v-if="configStep === 'preview'" class="config-flow">
          <p class="config-hint">预览内容已打码；写入将按此预览快照执行，参数或选择变更后预览失效。</p>
          <p v-if="configPreviewStale" class="config-hint stale-hint">参数或选择已变更，当前预览已失效，请返回重新预览。</p>
          <div class="config-devices-list">
            <div v-for="p in configPreviewData" :key="p.id" class="config-device-item">
              <div class="config-device-header" role="button" tabindex="0" :aria-expanded="configExpandedIds.includes(p.id)" @click="toggleConfigExpand(p.id)" @keydown.enter.prevent="toggleConfigExpand(p.id)" @keydown.space.prevent="toggleConfigExpand(p.id)">
                <span class="mono">{{ p.ip || ('#' + p.id) }}</span>
                <span v-if="configMode === 'clean_message_templates'" class="config-status info">简洁模板</span>
                <span v-if="p.ok" :class="['config-status', p.changed ? 'warn' : 'ok']">{{ p.changed ? '有变更' : '无变更' }}</span>
                <span v-else class="config-status err">错误</span>
                <span class="config-expand-icon">{{ configExpandedIds.includes(p.id) ? '▼' : '▶' }}</span>
              </div>
              <div v-if="configExpandedIds.includes(p.id)" class="config-content">
                <div v-if="p.ok && p.changed" class="config-diff">
                  <div v-for="(line, idx) in diffLines(p.original, p.replaced)" :key="idx" :class="['diff-line', 'diff-' + line.type]">
                    <span class="diff-prefix">{{ line.type === 'add' ? '+' : line.type === 'del' ? '-' : ' ' }}</span>{{ line.text }}
                  </div>
                </div>
                <pre v-else-if="p.ok" class="config-pre">{{ p.original }}</pre>
                <span v-else class="config-error">{{ p.error || '预览失败' }}</span>
              </div>
            </div>
          </div>
          <div class="config-btn-row">
            <button class="btn-cancel" :disabled="configBusy" @click="configStep = 'edit'">返回修改</button>
            <button class="btn-confirm danger-btn" @click="writeConfigs" :disabled="!configCanWrite">
              {{ configBusy ? '写入中...' : configPreviewStale ? '预览已失效' : '确认写入' }}
            </button>
          </div>
        </div>

        <div v-if="configStep === 'result'" class="config-flow">
          <p class="config-hint">写入逐台结果如下；失败台的回滚结果与快照 id 如实展示。再次写入需重新预览。</p>
          <div class="config-devices-list">
            <div v-for="r in configWriteResults" :key="r.id" class="config-device-item">
              <div class="config-device-header">
                <span class="mono">{{ r.ip || ('#' + r.id) }}</span>
                <span :class="['config-status', r.ok ? 'ok' : 'err']">
                  {{ r.ok ? (r.changed ? '已写入' : '无变更') : (r.unconfirmed ? '未确认' : '失败') }}
                </span>
                <span class="config-result-meta">
                  <span v-if="rollbackText(r)" :class="{ 'rollback-failed': r.rollback === 'failed' }">
                    {{ rollbackText(r) }}
                  </span>
                  <span v-if="r.snapshot_id !== undefined && r.snapshot_id !== null">
                    快照 #{{ r.snapshot_id }}
                  </span>
                </span>
              </div>
              <div v-if="!r.ok && r.error" class="config-content">
                <span class="config-error">{{ r.error }}</span>
              </div>
            </div>
          </div>
          <div class="config-btn-row">
            <button class="btn-cancel" :disabled="configBusy" @click="configStep = 'read'">重新读取</button>
            <button class="btn-confirm" :disabled="configBusy" @click="closeConfigModal">关闭</button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.stale-hint {
  color: var(--warning, #f59e0b);
}
.config-result-meta {
  display: flex;
  gap: 10px;
  font-size: 12px;
  color: var(--text-muted, #64748b);
}
.rollback-failed {
  color: var(--danger, #ef4444);
  font-weight: 600;
}
.config-template-row {
  display: flex;
  gap: 8px;
  align-items: center;
  flex-wrap: wrap;
  margin-bottom: 8px;
}
.config-template-row .filter-select { flex: 1 1 160px; min-width: 0; }
</style>
