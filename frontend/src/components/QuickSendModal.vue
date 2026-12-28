<template>
  <div v-if="visible" class="modal-overlay" @click.self="close">
    <div class="modal modal-lg" v-modal-focus role="dialog" aria-modal="true" aria-label="快捷发送">
      <div class="modal-header">
        <h3>快捷发送</h3>
        <button type="button" class="modal-close" aria-label="关闭" @click="close">×</button>
      </div>
      <div class="modal-body">
        <MessagePanel
          v-model:mode="commMode"
          v-model:sender="fromSelected"
          v-model:dial-sender="dialSender"
          v-model:to-phone="toPhone"
          v-model:content="content"
          v-model:dial-phone="dialPhone"
          v-model:tts-text="ttsText"
          v-model:duration="dialDuration"
          :sending="sending"
          :dialing="dialing"
          :checking-dial-card="checkingDialCard"
          :hanging-up="hangingUp"
          :sms-pending="smsPending"
          :dial-status-text="dialStatusText"
          :dial-status-tone="dialStatusTone"
          :hangup-status-text="hangupStatusText"
          :hangup-status-tone="hangupStatusTone"
          @send="send"
          @send-again="confirmResend"
          @dial="dial"
          @hangup="hangup"
        />
      </div>
      <div class="modal-footer">
        <button type="button" class="btn-secondary" @click="close">关闭</button>
      </div>
    </div>
  </div>
</template>

<script setup>
import { watch } from 'vue'
import { useRoute } from 'vue-router'

import MessagePanel from './MessagePanel.vue'
import { useMessaging } from '../composables/useMessaging'
import { useAuthStore, useDialogStore, useNoticeStore } from '../stores'
import { closeQuickSend, quickSendPrefill as prefill, quickSendVisible as visible } from '../utils/quickSend'
import { currentSessionGeneration } from '../api/client'
import { fetchNumbersPage } from '../api/endpoints'

const route = useRoute()
const authStore = useAuthStore()
const dialogStore = useDialogStore()

const {
  commMode, fromSelected, dialSender, toPhone, content, dialPhone, ttsText, dialDuration,
  sending, dialing, checkingDialCard, hangingUp,
  smsPending, dialStatusText, dialStatusTone, hangupStatusText, hangupStatusTone,
  send, sendAgain, dial, hangup
} = useMessaging()

function close() {
  closeQuickSend()
}

// 切页即收起，避免设备页同时出现面板与弹窗两份发送区。
watch(() => route.fullPath, () => { if (visible.value) close() })

// 打开时按来源带入参数：号码行「发送/拨号」带入发送卡与拨号模式，
// 顶部入口只打开面板，保留上次表单内容（未决短信状态同一份）。
watch(visible, open => {
  if (!open) return
  const next = prefill.value || {}
  if (next.mode) commMode.value = next.mode
  if (next.sender) fromSelected.value = next.sender
  if (next.dialSender) dialSender.value = next.dialSender
  if (next.toPhone !== undefined) toPhone.value = next.toPhone
  if (next.dialPhone !== undefined) dialPhone.value = next.dialPhone
  if (next.content !== undefined) content.value = next.content
  if (next.replyCard) {
    // 收件箱回复：按 deviceId + 槽位（+ 实例）找原接收卡再选中，找不到就留空让用户手选
    fromSelected.value = ''
    resolveReplyCard(next.replyCard).then(ok => {
      if (!ok && visible.value) {
        useNoticeStore().set('未找到原接收卡（设备可能已换卡），请手动选择发送卡', 'warn')
      }
    })
  }
})

// 发送卡值格式与 SenderSelect 一致：deviceId|slot|number|instance_id
async function resolveReplyCard(card) {
  try {
    const { items } = await fetchNumbersPage({ pageSize: 500 })
    const hit = items.find(n => n.deviceId === card.deviceId && n.slot === card.slot &&
      (!card.instanceId || (n.instance_id || '') === card.instanceId))
    if (!hit || !hit.number) return false
    fromSelected.value = [hit.deviceId, hit.slot, hit.number, hit.instance_id ?? ''].join('|')
    return true
  } catch {
    return false
  }
}

async function confirmResend() {
  const generation = currentSessionGeneration()
  const expected = [commMode.value, fromSelected.value, toPhone.value, content.value, smsPending.value]
  const ok = await dialogStore.confirm({
    title: '确认再发一条短信？', danger: true, confirmText: '再次发送',
    message: '本次将使用新的请求号。如果上一条已经发出，对方可能收到两条短信。'
  })
  if (!ok || !visible.value || authStore.status !== 'authed' || generation !== currentSessionGeneration()) return
  const unchanged = () => expected[4] && [commMode.value, fromSelected.value, toPhone.value, content.value, smsPending.value]
    .every((value, index) => value === expected[index])
  if (!unchanged()) {
    useNoticeStore().set('短信表单或上次状态已变化，请重新确认是否再次发送。', 'warn')
    return
  }
  const sameSession = await authStore.verifyCurrentSession()
  if (!visible.value || authStore.status !== 'authed' || generation !== currentSessionGeneration()) return
  if (!sameSession || !unchanged()) {
    useNoticeStore().set('无法确认当前会话或表单已变化，本次未重新发送。', 'warn')
    return
  }
  await sendAgain()
}
</script>
