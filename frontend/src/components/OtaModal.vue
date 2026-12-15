<template>
  <div class="modal-overlay" @click.self="emit('close')">
    <div class="modal modal-lg" role="dialog" aria-modal="true" :aria-label="targetLabel ? '单台 OTA 升级' : '批量 OTA 升级'">
      <div class="modal-header">
        <h3>{{ targetLabel ? '单台 OTA 升级' : '批量 OTA 升级' }}</h3>
        <button type="button" class="modal-close" aria-label="关闭" :disabled="loading || upgrading" @click="emit('close')">×</button>
      </div>
      <div class="modal-body">
        <p v-if="targetLabel" class="modal-hint">仅操作 {{ targetLabel }}，不影响批量勾选。</p>
        <!-- 阶段文案：检查/下发/回读分开；只检查失败不说已触发升级 -->
        <p v-if="phaseText" class="modal-hint ota-phase" role="status">{{ phaseText }}</p>
        <div v-if="results.length === 0 && !loading" class="ota-check-section">
          <p>点击按钮检查选中设备的版本信息</p>
          <button class="btn-check" :disabled="loading" @click="emit('check')">
            {{ loading ? '正在检查...' : '检查版本' }}
          </button>
        </div>

        <div v-if="loading && results.length === 0" class="ota-loading">
          <p><span class="spinner" aria-hidden="true"></span> 正在检查版本...</p>
        </div>
        <div v-else-if="results.length > 0" class="ota-results">
          <div class="ota-summary">
            <span class="ota-updatable">{{ updatableCount }} 台可升级</span>
            <span class="ota-latest">{{ latestCount }} 台已是最新</span>
            <span v-if="upgradedCount" class="ota-updatable">{{ upgradedCount }} 台已升级确认</span>
            <span v-if="pendingCount" class="ota-pending">{{ pendingCount }} 台结果未确认</span>
            <span class="ota-failed">{{ failedCount }} 台失败</span>
          </div>
          <p v-if="pendingCount && upgradeLaunched" class="modal-hint">
            未确认表示升级已下发但设备可能仍在重启、版本回读未确认，
            请稍后重新检查版本，勿重复升级。
          </p>
          <p v-else-if="pendingCount" class="modal-hint">
            未确认表示版本检查未拿到明确结果，尚未发起升级；
            可重新检查后再决定是否升级。
          </p>
          <div class="ota-list">
            <div
              v-for="r in results"
              :key="r.id"
              class="ota-item"
              :class="{ 'has-update': r.ok && r.hasUpdate, 'failed': isFailed(r), 'pending': isPending(r) }"
            >
              <div class="ota-ip">{{ r.ip || ('#' + r.id) }}</div>
              <div class="ota-version">
                <span v-if="r.status === 'upgraded'">
                  已升级确认: {{ r.currentVer || '-' }}
                </span>
                <span v-else-if="isPending(r)" class="version-pending">
                  结果未确认{{ r.newVer ? '（目标 ' + r.newVer + '）' : '' }}：{{ r.error || (upgradeLaunched ? '升级已下发，设备可能重启中' : '检查未拿到明确结果，尚未发起升级') }}
                </span>
                <span v-else-if="r.ok && r.hasUpdate">
                  <span class="version-current">{{ r.currentVer || '-' }}</span>
                  <span class="version-arrow">→</span>
                  <span class="version-new">{{ r.newVer }}</span>
                </span>
                <span v-else-if="r.ok || r.status === 'latest'">已是最新: {{ r.currentVer || '-' }}</span>
                <span v-else class="version-error">{{ r.error || '检查失败' }}</span>
              </div>
            </div>
          </div>
        </div>
      </div>
      <div class="modal-footer">
        <button class="btn-cancel" :disabled="loading || upgrading" @click="emit('close')">关闭</button>
        <button
          v-if="results.length > 0"
          class="btn-preview"
          :disabled="loading || upgrading"
          @click="emit('check')"
        >
          {{ loading ? '检查中...' : '重新检查' }}
        </button>
        <button v-if="results.length > 0" type="button" class="btn-upgrade" :disabled="loading || upgrading || !updatableCount" @click="emit('upgrade')">
          {{ upgrading ? '升级中...' : `升级（${updatableCount} 台）` }}
        </button>
      </div>
    </div>
  </div>
</template>

<script setup>
import { computed } from 'vue'

const props = defineProps({
  targetLabel: { type: String, default: '' },
  results: { type: Array, default: () => [] },
  loading: { type: Boolean, default: false },
  upgrading: { type: Boolean, default: false },
  // 阶段文案与是否已实际下发升级（复核 09），由 useOta 维护。
  phaseText: { type: String, default: '' },
  upgradeLaunched: { type: Boolean, default: false }
})

const emit = defineEmits(['check', 'upgrade', 'close'])

function isPending(r) {
  return r.status === 'pending' || r.status === 'unknown' || r.pending === true
}
function isFailed(r) {
  return !r.ok && !isPending(r) && r.status !== 'latest'
}

const updatableCount = computed(
  () =>
    props.results.filter(
      r => r.ok && r.hasUpdate && r.status !== 'upgraded' && !isPending(r)
    ).length
)
const latestCount = computed(
  () => props.results.filter(r => r.status === 'latest' || (r.ok && !r.hasUpdate && r.status !== 'upgraded')).length
)
const upgradedCount = computed(() => props.results.filter(r => r.status === 'upgraded').length)
const pendingCount = computed(() => props.results.filter(isPending).length)
const failedCount = computed(() => props.results.filter(isFailed).length)
</script>

<style scoped>
.ota-pending {
  color: var(--warning, #f59e0b);
  font-weight: 600;
}
.ota-item.pending {
  background: rgba(245, 158, 11, 0.06);
  border-left: 3px solid var(--warning, #f59e0b);
}
.version-pending {
  color: var(--warning, #f59e0b);
}
</style>
