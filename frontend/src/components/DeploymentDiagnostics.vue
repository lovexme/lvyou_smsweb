<script setup>
import { computed } from 'vue'

const props = defineProps({ deployment: { type: Object, required: true } })
const network = computed(() => props.deployment.network)
const checks = computed(() => props.deployment.checks)
const inferred = computed(() => {
  if (network.value?.mode === 'likely_host') return 'host'
  if (network.value?.mode === 'likely_bridge') return 'bridge'
  return null
})
const mismatch = computed(() => inferred.value && props.deployment.networkMode &&
  inferred.value !== props.deployment.networkMode)
</script>

<template>
  <section v-if="deployment.container || network || checks" class="diagnostics" aria-label="部署诊断">
    <div v-if="deployment.container">
      <p>容器网络（部署声明）：{{ deployment.networkMode || '未声明' }}</p>
      <p v-if="network">网卡推测：{{ inferred === 'host' ? '可能是 Host' : inferred === 'bridge' ? '可能是 Bridge' : '无法判断' }}</p>
      <p v-if="mismatch" class="attention">推测与声明不一致，请核对 NAS 的网络设置。</p>
      <p class="note">实际模式以容器管理面板为准。Host 使用 SERVER_PORT，Bridge 使用对外映射端口。</p>
    </div>
    <template v-if="network">
      <div>
        <p>自动扫描范围：<code>{{ network.automatic || '未选定' }}</code></p>
        <p v-if="network.warning" class="attention">{{ network.warning }}</p>
        <p v-if="!network.automatic" class="note">到设备页点「扫描」，先填一台板子的内网 IPv4，连接成功后再指定网段。</p>
      </div>
      <details v-if="network.interfaces?.length || network.choices?.length">
        <summary>查看 IPv4 网卡与候选网段</summary>
        <ul>
          <li v-for="nic in network.interfaces" :key="[nic.name, nic.address, nic.cidr].join('/')">
            <strong>{{ nic.name }}</strong><span v-if="nic.virtual"> · 虚拟接口</span>
            <code>{{ nic.address }} · {{ nic.cidr }}</code>
          </li>
        </ul>
        <p v-for="choice in network.choices" :key="choice.cidr" class="note">
          候选 <code>{{ choice.cidr }}</code> · {{ choice.source }}
        </p>
      </details>
    </template>
    <template v-if="checks">
      <p v-if="checks.dbWritable === false" class="attention" role="alert">数据库写入检查未通过，请核对卷权限和剩余空间。</p>
      <p v-if="checks.mount === 'unconfirmed'" class="attention">未确认数据目录挂载。更新前请在 NAS 核对原数据卷并独立备份。</p>
      <details>
        <summary>查看存储与回调检查</summary>
        <p v-if="checks.dbWritable === true">数据库写入检查通过</p>
        <p v-if="checks.mount === 'detected'">检测到挂载，更新前仍需核对原卷和备份。</p>
        <p v-if="typeof checks.requireExistingDb === 'boolean'">启动时{{ checks.requireExistingDb ? '必须有原数据库' : '允许创建新数据库' }}</p>
        <p v-if="typeof checks.upgradeBackup === 'boolean'">
          {{ checks.upgradeBackup ? '检测到本次升级备份' : '未检测到本次升级备份，新装时属正常情况。' }}
        </p>
        <p v-if="typeof checks.ipv6Listening === 'boolean'">面板 IPv6 监听{{ checks.ipv6Listening ? '已开启' : '未开启' }}。设备扫描仅支持 IPv4。</p>
        <p v-if="checks.callbackHint">{{ checks.callbackHint }}</p>
        <p class="note">请核对设备能否访问回调地址和面板对外端口。此处未测试设备回连。</p>
      </details>
    </template>
  </section>
</template>

<style scoped>
.diagnostics {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 10px;
  line-height: 1.6;
  overflow-wrap: anywhere;
  border-top: 1px solid var(--border);
  padding: 12px 0 4px;
}
.note, details, .attention { font-size: 13px; }
.note { margin-top: 4px; }
.attention {
  margin-top: 4px;
  color: var(--text-primary);
  padding: 7px 10px;
  border-inline-start: 3px solid var(--warning);
  border-radius: var(--radius-sm);
  background: var(--warning-glow);
}
details { min-width: 0; border-radius: var(--radius-md); background: var(--bg-input); }
summary { cursor: pointer; padding: 10px 12px; color: var(--text-primary); font-weight: 500; }
summary:focus-visible { outline: 2px solid var(--primary); border-radius: inherit; }
details[open] { padding-bottom: 6px; }
details p, li { padding: 0 12px 6px; }
ul { list-style: none; }
li code { display: block; }
code { font-size: 13px; color: var(--text-primary); }
</style>
