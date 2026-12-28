<script setup>
import AppIcon from './AppIcon.vue'
import { ref } from 'vue'
import { storeToRefs } from 'pinia'

import { useDevicesStore, useNoticeStore } from '../stores'
import { isNumberAvailable, numberAvailabilityLabel } from '../utils/v511'
import { copyText } from '../utils/clipboard'
import { openQuickSend } from '../utils/quickSend'
import { loadNumberRemarks, numberRemark, setNumberRemark } from '../utils/numberRemarks'
import { useDialogStore } from '../stores/dialog'

const devicesStore = useDevicesStore()
const noticeStore = useNoticeStore()
const dialogStore = useDialogStore()
const { filteredNumbers } = storeToRefs(devicesStore)
const remarks = ref(loadNumberRemarks())

// 发送卡值格式与 SenderSelect 一致：deviceId|slot|number|instance_id
function senderValue(n) {
  return [n.deviceId, n.slot, n.number, n.instance_id ?? ''].join('|')
}

function quickSms(n) {
  openQuickSend({ mode: 'sms', sender: senderValue(n) })
}

function quickDial(n) {
  openQuickSend({ mode: 'dial', dialSender: senderValue(n) })
}

async function editRemark(n) {
  const current = numberRemark(n, remarks.value)
  const value = await dialogStore.prompt({
    title: '编辑号码备注',
    label: `SIM${n.slot} · ${n.number}（最多 80 字，清空可删除备注）：`,
    defaultValue: current,
    placeholder: '例如：主用卡、告警接收'
  })
  if (value === null) return
  remarks.value = setNumberRemark(remarks.value, n, value)
  noticeStore.set(String(value).trim() ? '号码备注已保存' : '号码备注已清除', 'ok')
}

// 号码一键复制：长号码手动框选麻烦，且手机端容易误触拨号。
async function copyNumber(n) {
  const ok = await copyText(n.number)
  noticeStore.set(ok ? '已复制号码 ' + n.number : '复制失败，请手动选择号码', ok ? 'ok' : 'warn')
}
</script>

<template>
  <div v-if="filteredNumbers.length || !devicesStore.numbersStale" class="numbers-table" role="region" aria-label="号码列表" :tabindex="filteredNumbers.length ? 0 : undefined">
    <p v-if="!filteredNumbers.length && devicesStore.loading" class="empty-state compact" role="status">加载中…</p>
    <div v-else-if="filteredNumbers.length === 0" class="empty-state compact" role="status">
      <div class="empty-icon" aria-hidden="true">
        <AppIcon name="numbers" />
      </div>
      <p>{{ devicesStore.searchText || devicesStore.groupFilter !== 'all' ? '无符合筛选的号码' : '暂无号码数据' }}</p>
    </div>
    <table v-else>
      <thead>
        <tr>
          <th scope="col">号码</th><th scope="col">运营商</th><th scope="col">设备</th><th scope="col">IP</th><th scope="col">分组</th><th scope="col">槽位</th><th scope="col">状态</th><th scope="col">操作</th>
        </tr>
      </thead>
      <tbody>
        <!-- 无卡（available=false）历史号码保留展示并打不可用标记，
             仅移出发送候选（复核 05）。 -->
        <tr
          v-for="n in filteredNumbers"
          :key="String(n.deviceId) + '-' + String(n.slot)"
          :class="{ 'number-unavailable': !isNumberAvailable(n) }"
        >
          <td class="mono">{{ n.number }}<small v-if="numberRemark(n, remarks)" class="number-remark">{{ numberRemark(n, remarks) }}</small></td>
          <td>{{ n.operator || '-' }}</td>
          <td>{{ n.alias || n.deviceName }}</td>
          <td class="mono">{{ n.ip }}</td>
          <td>{{ n.grp || 'auto' }}</td>
          <td>SIM{{ n.slot }}</td>
          <td>
            <span :class="['status-badge', isNumberAvailable(n) ? 'online' : 'warn']">
              {{ numberAvailabilityLabel(n) }}
            </span>
          </td>
          <td class="row-actions">
            <button
              type="button"
              class="btn-ghost btn-sm"
              :aria-label="(numberRemark(n, remarks) ? '编辑号码备注 ' : '添加号码备注 ') + n.number"
              :title="numberRemark(n, remarks) || '添加号码备注'"
              @click="editRemark(n)"
            >
              <AppIcon name="edit" :size="16" />备注
            </button>
            <button
              type="button"
              class="btn-ghost btn-sm"
              :aria-label="'复制号码 ' + n.number"
              :title="'复制号码 ' + n.number"
              @click="copyNumber(n)"
            >
              <AppIcon name="copy" :size="16" />复制
            </button>
            <button
              type="button"
              class="btn-ghost btn-sm"
              :disabled="!isNumberAvailable(n)"
              :aria-label="'用此号码发送短信 ' + n.number"
              :title="isNumberAvailable(n) ? '用此号码发送短信' : '该号码当前不可用'"
              @click="quickSms(n)"
            >
              发送
            </button>
            <button
              type="button"
              class="btn-ghost btn-sm"
              :disabled="!isNumberAvailable(n)"
              :aria-label="'用此号码拨号 ' + n.number"
              :title="isNumberAvailable(n) ? '用此号码拨号' : '该号码当前不可用'"
              @click="quickDial(n)"
            >
              拨号
            </button>
          </td>
        </tr>
      </tbody>
    </table>
    <!-- 分页器只在 NumbersView 渲染一处（修原版双分页，F-20） -->
  </div>
</template>

<style scoped>
.row-actions { white-space: nowrap; }
.row-actions .btn-ghost { display: inline-flex; align-items: center; gap: 4px; }
.number-unavailable {
  color: var(--text-secondary);
}
.number-remark {
  display: block;
  margin-top: 2px;
  font-size: 12px;
  font-weight: 400;
  line-height: 1.4;
  color: var(--text-secondary);
  word-break: break-word;
}
</style>
