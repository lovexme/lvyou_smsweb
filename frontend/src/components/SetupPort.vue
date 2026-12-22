<script setup>
import { computed, ref, watch } from 'vue'
import { portExample } from '../utils/setup'

const props = defineProps({ deployment: { type: Object, required: true } })
const servicePort = computed(() => props.deployment.port)
const port = ref(String(servicePort.value))
watch(servicePort, (next, prev) => { if (port.value === String(prev)) port.value = String(next) })
const options = computed(() => portExample(props.deployment, port.value))
</script>

<template>
  <details class="port-guide">
    <summary>如何修改端口？<span>当前监听 {{ servicePort }}</span></summary>
    <div class="guide-body">
      <label for="setup-port">期望访问端口</label>
      <input id="setup-port" v-model="port" type="text" inputmode="numeric" autocomplete="off"
        :aria-invalid="!options" aria-describedby="port-tips" />
      <div id="port-tips" aria-live="polite">
        <p v-if="!options" class="error">端口须为 1 到 65535 的整数。</p>
        <template v-else>
          <p v-if="options.length > 1">请先在 NAS 面板确认网络模式，再选择对应配置。</p>
          <p v-for="item in options" :key="item.title">{{ item.title }}<code>{{ item.value }}</code></p>
        </template>
      </div>
      <p class="note">{{ deployment.container ? '这里只预览配置。完成初始化后在 NAS 面板修改，保留数据卷并重建容器。' : '这里只预览配置。完成初始化后修改环境变量并重启服务。' }}</p>
    </div>
  </details>
</template>

<style scoped>
.port-guide { border-top: 1px solid var(--frame); font-size: 13px; }
.port-guide summary { cursor: pointer; padding: 16px 22px; color: var(--ink); font-weight: 500; }
.port-guide summary span { float: right; color: var(--text-secondary); font-variant-numeric: tabular-nums; }
.guide-body { padding: 0 22px 20px; }
.guide-body p { margin-top: 9px; }
.guide-body code { padding: 5px 8px; user-select: all; display: block; margin-top: 5px; border-radius: 6px; background: var(--bg-input); color: var(--text-primary); }
@media (max-width: 370px) {
  .port-guide summary { padding-inline: 14px; }
  .guide-body { padding-inline: 14px; }
}
</style>
