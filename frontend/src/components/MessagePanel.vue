<template>
  <div ref="panel" class="sms-section" :class="{ folded: layout.collapsed }">
    <div class="section-header">
      <h2>消息发送</h2>
      <div class="mode-tabs" role="tablist" aria-label="发送模式">
        <button type="button" role="tab" :aria-selected="mode === 'sms'" :class="['mode-tab', { active: mode === 'sms' }]" @click="layout.collapsed = false; emit('update:mode', 'sms')">短信</button>
        <button type="button" role="tab" :aria-selected="mode === 'dial'" :class="['mode-tab', { active: mode === 'dial' }]" @click="layout.collapsed = false; emit('update:mode', 'dial')">拨号</button>
      </div>
      <button v-if="mode === 'sms' && auth.authed && auth.username" type="button"
        class="fold template-toggle" :aria-expanded="templatesOpen && !layout.collapsed"
        aria-label="常用短信模板" @click="toggleTemplates">模板</button>
      <button type="button" class="fold" :aria-expanded="!layout.collapsed" @click="layout.collapsed = !layout.collapsed">
        {{ layout.collapsed ? '展开 ▾' : '收起 ▴' }}
      </button>
    </div>
    <div v-show="!layout.collapsed" class="compose-fields">
    <SmsTemplates v-if="templatesOpen && mode === 'sms' && auth.authed && auth.username"
      :key="auth.username" :user="auth.username" :content="content" :sending="sending" @insert="insertTemplate" />
    <div v-show="mode === 'sms'" class="form-grid">
      <SenderSelect :value="sender" @update:value="emit('update:sender', $event)" />
      <input :value="toPhone" class="form-input" placeholder="收件人号码" inputmode="tel" @input="emit('update:toPhone', $event.target.value)" />
      <textarea ref="smsInput" :value="content" class="form-textarea" placeholder="短信内容（最多500字）..." rows="2" @input="emit('update:content', $event.target.value)"></textarea>
      <div v-if="smsPending" :class="['sms-pending', smsPending === 'unknown' ? 'tone-warn-box' : 'tone-err-box']" role="alert">
        <span v-if="smsPending === 'unknown'">
          上次发送结果未确认（可能已下发）。查询结果只读取发送记录，不会重复下发；
          修改号码/内容/发送卡后将按新短信发送。
        </span>
        <span v-else>
          上次发送明确失败，表单已保留。查询结果只读取发送记录；
          修改号码/内容/发送卡后将按新短信发送。
        </span>
        <button
          type="button"
          class="btn-send-again"
          :disabled="sending"
          title="生成新请求号再发一条；若上次其实已下发，可能收到两条"
          @click="emit('send-again')"
        >
          再次发送（新请求号）
        </button>
      </div>
      <button class="btn-send" :disabled="sending || !sender || !toPhone || !content" @click="emit('send')">
        {{ sending ? '发送中...' : smsPending ? '查询上次结果' : '发送' }}
      </button>
    </div>

    <div v-show="mode === 'dial'" class="form-grid">
      <SenderSelect :value="dialSender" :disabled="dialing || hangingUp" @update:value="emit('update:dialSender', $event)" />
      <input :value="dialPhone" class="form-input" placeholder="拨打的号码" inputmode="tel" @input="emit('update:dialPhone', $event.target.value)" />
      <textarea :value="ttsText" class="form-textarea" placeholder="TTS内容（可选，最多500字）..." rows="2" @input="emit('update:ttsText', $event.target.value)"></textarea>
      <div class="dial-actions">
        <label class="duration-label">
          通话时长（秒）
          <input
            :value="duration"
            class="form-input duration-input"
            type="number"
            min="10"
            max="3600"
            step="1"
            @input="emit('update:duration', $event.target.value === '' ? '' : Number($event.target.value))"
          />
        </label>
        <button class="btn-send" :disabled="dialing || hangingUp || !dialSender || !dialPhone" @click="emit('dial')">
          {{ dialing ? '拨号中...' : '拨号' }}
        </button>
        <button class="btn-hangup" :disabled="hangingUp || !dialSender" @click="emit('hangup')" :title="checkingDialCard ? '取消尚未发出的拨号' : '挂断当前所选卡的通话，切换目标时需确认'">
          {{ checkingDialCard ? '取消拨号' : hangingUp ? '挂机中...' : '挂机' }}
        </button>
      </div>
      <p v-if="dialSender && !checkingDialCard" class="call-status">挂机目标为设备 #{{ dialSender.split('|')[0] }} · SIM{{ dialSender.split('|')[1] }}</p>
      <!-- 拨号/挂机结果持久展示：已受理≠完成；挂机目标为点击时快照，
           切换发送卡不影响已发起挂机的目标展示。 -->
      <p v-if="dialStatusText" :class="['call-status', 'tone-' + dialStatusTone]" role="status">
        {{ dialStatusText }}
      </p>
      <p v-if="hangupStatusText" :class="['call-status', 'tone-' + hangupStatusTone]" role="status">
        {{ hangupStatusText }}
      </p>
    </div>
    </div>
  </div>
</template>

<script setup>
import { nextTick, ref } from 'vue'
import { useAuthStore } from '../stores'
import SmsTemplates from './SmsTemplates.vue'
import { useLayout } from '../composables/useLayout'
const layout = useLayout()
const panel = ref(null)
const auth = useAuthStore()
const templatesOpen = ref(false)
const smsInput = ref(null)

function toggleTemplates() {
  templatesOpen.value = layout.collapsed || !templatesOpen.value
  layout.collapsed = false
}

function insertTemplate(text) {
  emit('update:content', text)
  templatesOpen.value = false
  nextTick(() => {
    smsInput.value?.focus()
    smsInput.value?.setSelectionRange(text.length, text.length)
  })
}

function focusNumber() {
  panel.value?.scrollIntoView({ block: 'center' })
  const inputs = panel.value?.querySelectorAll('input[inputmode="tel"]')
  Array.from(inputs || []).find(el => el.getClientRects().length)?.focus({ preventScroll: true })
}
defineExpose({ focusNumber })
import SenderSelect from './SenderSelect.vue'

defineProps({
  mode: { type: String, default: 'sms' },
  sender: { type: String, default: '' },
  dialSender: { type: String, default: '' },
  toPhone: { type: String, default: '' },
  content: { type: String, default: '' },
  dialPhone: { type: String, default: '' },
  ttsText: { type: String, default: '' },
  duration: { type: [Number, String], default: 175 },
  // loading 为旧版兼容 prop；新版按动作分别传 sending/dialing/hangingUp。
  loading: { type: Boolean, default: false },
  sending: { type: Boolean, default: false },
  checkingDialCard: Boolean,
  dialing: { type: Boolean, default: false },
  hangingUp: { type: Boolean, default: false },
  // 'unknown' | 'failed' | null：当前表单对应未决短信尝试
  smsPending: { type: String, default: null },
  dialStatusText: { type: String, default: '' },
  dialStatusTone: { type: String, default: 'info' },
  hangupStatusText: { type: String, default: '' },
  hangupStatusTone: { type: String, default: 'info' }
})

const emit = defineEmits([
  'update:mode',
  'update:sender',
  'update:dialSender',
  'update:toPhone',
  'update:content',
  'update:dialPhone',
  'update:ttsText',
  'update:duration',
  'send',
  'send-again',
  'dial',
  'hangup'
])
</script>

<style scoped>
.template-toggle { color:var(--primary) }
.template-toggle[aria-expanded="true"] { background:var(--primary-glow) }
@media (max-width: 480px) {
  .section-header .mode-tab,.section-header .fold { padding:8px; font-size:12px }
}
.dial-actions {
  display: flex;
  gap: 10px;
  align-items: stretch;
  flex-wrap: wrap;
}
.duration-label {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
  color: var(--text-muted, #64748b);
}
.duration-input {
  width: 90px;
}
.dial-actions .btn-send {
  flex: 1;
}
.btn-hangup {
  background: var(--danger-glow, rgba(239, 68, 68, 0.12));
  border: 1px solid var(--danger, #ef4444);
  color: var(--danger, #ef4444);
  border-radius: var(--radius-md, 10px);
  padding: 0 22px;
  cursor: pointer;
  font-weight: 600;
  font-size: 14px;
  transition: all 0.2s cubic-bezier(0.4, 0, 0.2, 1);
}
.btn-hangup:hover:not(:disabled) {
  background: var(--danger, #ef4444);
  color: #fff;
}
.btn-hangup:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}
.sms-pending.tone-err-box { border-color: var(--danger, #ef4444); }
.sms-pending {
  display: flex;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
  padding: 10px 14px;
  border: 1px solid var(--warning, #f59e0b);
  border-radius: var(--radius-md, 10px);
  font-size: 13px;
  line-height: 1.6;
  color: var(--text-primary, #f1f5f9);
}
.btn-send-again {
  background: none;
  border: 1px solid var(--warning, #f59e0b);
  color: var(--warning, #f59e0b);
  border-radius: var(--radius-md, 10px);
  padding: 6px 14px;
  cursor: pointer;
  font-weight: 600;
  font-size: 13px;
  flex-shrink: 0;
}
.btn-send-again:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}
.call-status {
  margin: 0;
  font-size: 13px;
  line-height: 1.6;
}
.call-status.tone-ok { color: var(--success, #22c55e); }
.call-status.tone-warn { color: var(--warning, #f59e0b); }
.call-status.tone-err { color: var(--danger, #ef4444); }
.call-status.tone-info { color: var(--text-muted, #64748b); }
</style>
