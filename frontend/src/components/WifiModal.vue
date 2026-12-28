<template>
  <div class="modal-overlay" @click.self="emit('close')">
    <div class="modal" v-modal-focus role="dialog" aria-modal="true" aria-label="批量配置 WiFi">
      <div class="modal-header">
        <h3>批量配置 WiFi</h3>
        <button type="button" class="modal-close" aria-label="关闭" :disabled="loading" @click="emit('close')">×</button>
      </div>
      <div class="modal-body">
        <input :value="ssid" class="form-input" aria-label="WiFi 名称 (SSID)" placeholder="WiFi 名称 (SSID)" @input="emit('update:ssid', $event.target.value)" />
        <input :value="password" class="form-input" type="password" aria-label="WiFi 密码" placeholder="WiFi 密码（8-63位，开放网络留空）" autocomplete="off" @input="emit('update:password', $event.target.value)" />
        <p class="modal-hint">
          先预览确认设备集与目标 WiFi，再执行；表单或选择变更后预览失效，需重新预览。
          SSID 区分大小写，SSID 和密码首尾空格不会被去除。
        </p>
        <p v-if="previewStale" class="modal-hint stale-hint" role="status">表单或选择已变更，当前预览已失效，请重新预览。</p>

        <div v-if="results.length > 0" class="preview-section">
          <h4>预览结果（不写入设备）：</h4>
          <div class="preview-list">
            <div v-for="result in results" :key="result.id" class="preview-item">
              <span class="preview-ip">{{ result.ip || ('#' + result.id) }}</span>
              <span class="preview-alias">{{ result.alias || '(无别名)' }}</span>
              <span v-if="result.ok" class="preview-status ok">
                当前: {{ result.current_wifi || '(未知)' }} → 将改为: {{ result.new_wifi }}
              </span>
              <span v-else class="preview-status err">{{ result.error || '设备不存在' }}</span>
            </div>
          </div>
        </div>

        <div v-if="applyResults.length > 0" class="preview-section">
          <h4>执行结果：</h4>
          <div class="preview-list">
            <div v-for="result in applyResults" :key="result.id" class="preview-item">
              <span class="preview-ip">{{ result.ip || ('#' + result.id) }}</span>
              <span v-if="result.ok" class="preview-status ok">
                {{ result.verified ? '成功（已验证）' : '设备已受理（密码生效未验证）' }}{{ result.ssid ? '：' + result.ssid : '' }}
              </span>
              <span v-else class="preview-status err">{{ result.error || '配置失败' }}</span>
            </div>
          </div>
          <p class="modal-hint">失败台保留在弹窗中核对；重试需重新预览确认。</p>
          <FailedRetryBar :results="applyResults" @retry="emit('retry', $event)" />
        </div>
      </div>
      <div class="modal-footer">
        <button class="btn-cancel" :disabled="loading" @click="emit('close')">取消</button>
        <button class="btn-preview" :disabled="loading" @click="emit('preview')">
          {{ loading ? '处理中...' : '预览' }}
        </button>
        <button class="btn-confirm" :disabled="loading || !canApply" @click="emit('apply')">
          {{ canApply ? '确认执行' : '先预览后执行' }}
        </button>
      </div>
    </div>
  </div>
</template>

<script setup>
import FailedRetryBar from './FailedRetryBar.vue'

defineProps({
  ssid: { type: String, default: '' },
  password: { type: String, default: '' },
  results: { type: Array, default: () => [] },
  applyResults: { type: Array, default: () => [] },
  loading: { type: Boolean, default: false },
  canApply: { type: Boolean, default: false },
  previewStale: { type: Boolean, default: false }
})

const emit = defineEmits(['update:ssid', 'update:password', 'preview', 'apply', 'retry', 'close'])
</script>

<style scoped>
.stale-hint {
  color: var(--warning, #f59e0b);
}
.preview-error {
  color: var(--danger, #ef4444);
}
</style>
