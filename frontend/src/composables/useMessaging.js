import { computed, ref } from 'vue'

import { apiErrorText, fetchNumbersPage, dialDevice, hangupDevice, sendSms } from '../api/endpoints'
import {
  callStatusView,
  createSmsSendState,
  isUnknownSmsError,
  markSmsOutcome,
  planSmsAttempt,
  smsFingerprint,
  smsPendingOutcome
} from '../utils/v511'
import { resetSmsSendState, smsErrorView, smsStatusView } from '../utils/v521'
import { registerSessionReset } from '../utils/sessionReset'
import { verifySender } from '../utils/senderCheck'
import { useDialogStore } from '../stores/dialog'
import { useNotice } from './useNotice'

// 短信 + 拨号 + 挂机。v5.1.1（复核 02/03）：
// - 短信首次点击即生成并保存 client_request_id + 内容指纹；结果不明
//   （超时/断网/5xx）保留表单，原样重试复用同一请求号；内容改动或
//   用户明确点「再次发送」才换新号；成功后清状态。5s 拦截从首次
//   点击起算（逻辑见 utils/v511.js，有 Node 测试覆盖）；
// - 拨号/挂机按 status ∈ accepted|completed|failed|unknown 展示，
//   旧响应无 status 按 unknown，不把已受理报成完成，拨号完成不写
//   对方已接通；挂机目标在点击时快照，切换发送卡不影响其展示。
// - v5.2.1 P1-13：短信按 data.status 分文案（受理≠已发送、
//   明确失败≠未确认），catch 先读 body status，逻辑见 utils/v521。
const commMode = ref('sms')
const fromSelected = ref('')
const dialSender = ref('')
const toPhone = ref('')
const content = ref('')
const dialPhone = ref('')
const ttsText = ref('')
const dialDuration = ref(175)

const sending = ref(false)
const dialing = ref(false)
const checkingDialCard = ref(false)
let dialAttempt = 0
const hangingUp = ref(false)

// 未决短信提示（与当前表单指纹绑定）：unknown/failed 时表单下方展示
// 复用说明 + 「再次发送（新请求号）」入口。版本号触发 computed 重算。
const _smsState = createSmsSendState()
const _smsStateVersion = ref(0)
// 最近一次拨号/挂机结果行（notice 会自动消失，此处持久展示）。
const dialStatusText = ref('')
const dialStatusTone = ref('info')
const hangupStatusText = ref('')
const hangupStatusTone = ref('info')
// 已发起挂机的目标快照 {deviceId, slot, label}。
const hangupTarget = ref(null)
let lastDialTarget = null

// P1-14 会话失效/登出统一清理：短信/拨号表单、未决请求号（含内容
// 指纹）、结果行与挂机目标全部清，防跨账号残留与明文复用。
let _sessionSeq = 0
export function resetMessagingSession() {
  _sessionSeq++
  dialAttempt++
  checkingDialCard.value = false
  commMode.value = 'sms'
  fromSelected.value = ''
  dialSender.value = ''
  toPhone.value = ''
  content.value = ''
  dialPhone.value = ''
  ttsText.value = ''
  dialDuration.value = 175
  sending.value = false
  dialing.value = false
  hangingUp.value = false
  resetSmsSendState(_smsState)
  _smsStateVersion.value++
  dialStatusText.value = ''
  dialStatusTone.value = 'info'
  hangupStatusText.value = ''
  hangupStatusTone.value = 'info'
  hangupTarget.value = null
  lastDialTarget = null
}
registerSessionReset(resetMessagingSession)

const PHONE_RE = /^\+?[0-9]{5,15}$/
const SMS_MAX_LEN = 500
const TTS_MAX_LEN = 500
const DURATION_MIN = 10
const DURATION_MAX = 3600

function parseSenderValue(target = fromSelected) {
  const raw = String(target.value || '')
  const parts = raw.split('|')
  if (parts.length !== 4 || !parts[3].trim() || !parts[2].trim() || !parts[0] || !parts[1]) return null
  const deviceId = Number(parts[0])
  const slot = Number(parts[1])
  if (!Number.isInteger(deviceId) || deviceId <= 0) return null
  if (slot !== 1 && slot !== 2) return null
  return { deviceId, slot, number: parts[2].trim(), instanceId: parts[3] }
}

function senderLabel(sender) {
  return `设备 #${sender.deviceId} · SIM${sender.slot}`
}

function currentSmsFingerprint() {
  const sender = parseSenderValue()
  const phone = toPhone.value.trim()
  const text = content.value.trim()
  if (!sender || !phone || !text) return ''
  return smsFingerprint({ deviceId: sender.deviceId, slot: sender.slot, instanceId: sender.instanceId, number: sender.number, phone, content: text })
}

// 当前表单是否对应一条结果未确认/失败待重试的短信（内容一改即消失，
// 因为改动后将按新内容生成新请求号）。
const smsPending = computed(() => {
  void _smsStateVersion.value
  const fp = currentSmsFingerprint()
  if (!fp) return null
  const outcome = smsPendingOutcome(_smsState, fp)
  return outcome === 'unknown' || outcome === 'failed' ? outcome : null
})

function newClientRequestId() {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID()
  }
  // 旧浏览器兜底：仍保证唯一性（后端只要求 ≤128 字符无控制符）。
  return (
    'req-' + Date.now().toString(36) + '-' +
    Math.random().toString(36).slice(2, 10) + Math.random().toString(36).slice(2, 10)
  )
}

export function useMessaging() {
  const { setNotice } = useNotice()

  const dialogStore = useDialogStore()
  async function checkCard(sender, seq, unchanged, active = () => true) {
    const current = () => seq === _sessionSeq && active() && unchanged()
    try {
      const ok = await verifySender(sender, fetchNumbersPage, current)
      if (seq !== _sessionSeq || !active()) return false
      if (!unchanged()) setNotice('表单已修改，本次未下发，请核对后重试。', 'warn')
      else if (!ok) setNotice('卡号已变化或不可用，本次未下发，请重新选择。', 'warn')
      else return true
    } catch {
      if (seq === _sessionSeq && active()) setNotice('卡号核对失败，本次未下发，请稍后重试。', 'warn')
    }
    return false
  }

  // forceNew=true 仅来自用户明确点「再次发送（新请求号）」。
  async function send({ forceNew = false } = {}) {
    if (sending.value) return
    const card = fromSelected.value, rawPhone = toPhone.value, rawText = content.value
    const unchanged = () => card === fromSelected.value && rawPhone === toPhone.value && rawText === content.value
    const phone = rawPhone.trim()
    const text = content.value.trim()
    if (!fromSelected.value || !phone || !text) {
      setNotice('请填写完整', 'err')
      return
    }
    const sender = parseSenderValue()
    if (!sender) {
      setNotice('请选择有效的发送卡号', 'err')
      return
    }
    if (!PHONE_RE.test(phone)) {
      setNotice('手机号格式不正确（5-15 位数字，可带 + 前缀）', 'err')
      return
    }
    if (Array.from(text).length > SMS_MAX_LEN) {
      setNotice(`短信内容超出长度限制（最多${SMS_MAX_LEN}字）`, 'err')
      return
    }
    const fingerprint = smsFingerprint({
      deviceId: sender.deviceId,
      slot: sender.slot,
      instanceId: sender.instanceId,
      number: sender.number,
      phone,
      content: text
    })
    const plan = planSmsAttempt(_smsState, fingerprint, Date.now(), newClientRequestId, {
      forceNew
    })
    _smsStateVersion.value++
    if (plan.action === 'blocked') {
      setNotice('相同短信在首次点击后 5 秒内已提交，请勿重复提交；如需再发一条请稍候或修改内容', 'warn')
      return
    }
    sending.value = true
    const seq = _sessionSeq
    function applyResult(view, data) {
      markSmsOutcome(_smsState, fingerprint, view.outcome, Date.now())
      _smsStateVersion.value++
      if (data?.finalize_failed) {
        setNotice(view.text + ' 发送记录未能完整保存，请核实后再操作，勿重复发送。', 'warn')
      } else if (data?.sender_binding_unverified === true) {
        setNotice(view.text + '（历史发送台账，未核实原发送卡号码；本次没有重新下发。）', 'warn')
      } else setNotice(view.text, view.tone)
      if (view.outcome === 'success' && unchanged()) {
        toPhone.value = ''
        content.value = ''
      }
    }
    try {
      if (!plan.reused && !(await checkCard(sender, seq, unchanged))) {
        if (seq === _sessionSeq) {
          markSmsOutcome(_smsState, fingerprint, 'not_dispatched', Date.now())
          _smsStateVersion.value++
        }
        return
      }
      if (seq !== _sessionSeq) return
      const resp = await sendSms({
        expected_number: sender.number,
        expected_instance_id: sender.instanceId,
        deviceId: sender.deviceId,
        phone,
        content: text,
        slot: sender.slot,
        client_request_id: plan.clientRequestId,
        replay_only: plan.reused,
        confirm_resend: forceNew && !plan.reused
      })
      if (seq !== _sessionSeq) return // 会话已清理，旧响应不写回
      const data = (resp && resp.data) || {}
      applyResult(smsStatusView(data), data)
    } catch (e) {
      if (seq !== _sessionSeq) return
      // P1-13：catch 先读 body status——502+status=failed 是
      // 明确失败不报未确认；无 body status 才按超时/5xx 猜。
      if (plan.reused) {
        // 查询调用失败不改变之前的发送状态，也不替换原请求号。
        setNotice('查询失败，已保留上次发送状态，请稍后重新查询。', 'warn')
        return
      }
      applyResult(smsErrorView(e, { resending: forceNew && !plan.reused }), e?.response?.data)
    } finally {
      if (seq === _sessionSeq) sending.value = false
    }
  }

  function sendAgain() {
    return send({ forceNew: true })
  }

  async function dial() {
    if (dialing.value || hangingUp.value) return
    const card = dialSender.value, rawPhone = dialPhone.value, rawTts = ttsText.value, rawDuration = dialDuration.value
    const unchanged = () => card === dialSender.value && rawPhone === dialPhone.value &&
      rawTts === ttsText.value && rawDuration === dialDuration.value
    const phone = dialPhone.value.trim()
    const tts = ttsText.value.trim()
    if (!dialSender.value || !phone) {
      setNotice('请填写完整', 'err')
      return
    }
    const sender = parseSenderValue(dialSender)
    if (!sender) {
      setNotice('请选择有效的拨号卡号', 'err')
      return
    }
    if (!PHONE_RE.test(phone)) {
      setNotice('手机号格式不正确（5-15 位数字，可带 + 前缀）', 'err')
      return
    }
    if (Array.from(tts).length > TTS_MAX_LEN) {
      setNotice(`TTS 文本超出长度限制（最多${TTS_MAX_LEN}字）`, 'err')
      return
    }
    const duration = Number(dialDuration.value)
    if (!Number.isInteger(duration) || duration < DURATION_MIN || duration > DURATION_MAX) {
      setNotice(`通话时长须为 ${DURATION_MIN}-${DURATION_MAX} 秒整数`, 'err')
      return
    }
    // 目标快照：请求期间切换发送卡不改变本次拨号的展示目标。
    const target = { ...sender, label: senderLabel(sender) }
    const attempt = ++dialAttempt
    checkingDialCard.value = true
    dialing.value = true
    const seq = _sessionSeq
    dialStatusText.value = `正在核对拨号卡（${target.label}）…`
    dialStatusTone.value = 'info'
    try {
      const verified = await checkCard(sender, seq, unchanged, () => attempt === dialAttempt)
      if (attempt !== dialAttempt || seq !== _sessionSeq) return
      checkingDialCard.value = false
      if (!verified) {
        dialStatusText.value = '拨号未下发，请核对卡号和表单。'
        return
      }
      if (seq !== _sessionSeq) return
      lastDialTarget = target
      dialStatusText.value = `拨号请求下发中（目标：${target.label}）...`
      const resp = await dialDevice({
        expected_number: sender.number,
        expected_instance_id: sender.instanceId,
        deviceId: sender.deviceId,
        phone,
        slot: sender.slot,
        tts,
        duration
      })
      if (seq !== _sessionSeq) return
      const view = callStatusView((resp && resp.data) || {}, 'dial', target.label)
      dialStatusText.value = view.text
      dialStatusTone.value = view.tone
      setNotice(view.text, view.tone)
      if (unchanged() && (view.status === 'completed' || view.status === 'accepted')) {
        dialPhone.value = ''
        ttsText.value = ''
      }
    } catch (e) {
      if (seq !== _sessionSeq) return
      const unknown = isUnknownSmsError(e)
      dialStatusText.value = unknown
        ? `拨号结果未知（目标：${target.label}），请核对设备/通话状态，勿假定已拨通`
        : `拨号明确失败（目标：${target.label}）：${apiErrorText(e, '拨号失败')}`
      dialStatusTone.value = unknown ? 'warn' : 'err'
      setNotice(dialStatusText.value, dialStatusTone.value)
    } finally {
      if (seq === _sessionSeq && attempt === dialAttempt) {
        checkingDialCard.value = false
        dialing.value = false
      }
    }
  }

  // 保留同卡一键挂机。与最近拨号目标不同则先核对，避免误挂。
  async function hangup() {
    if (hangingUp.value) return
    if (checkingDialCard.value) {
      // Invalidate this preflight before it resumes. No call command has left the browser.
      dialAttempt++
      checkingDialCard.value = false
      dialing.value = false
      dialStatusText.value = '已取消拨号，未向设备下发请求。'
      return
    }
    const sender = parseSenderValue(dialSender)
    if (!sender) {
      setNotice('请选择有效的拨号卡号后再挂机', 'err')
      return
    }
    const target = { ...sender, label: senderLabel(sender) }
    const seq = _sessionSeq
    if (lastDialTarget && (lastDialTarget.instanceId !== target.instanceId || lastDialTarget.label !== target.label || lastDialTarget.number !== target.number)) {
      const card = dialSender.value
      const ok = await dialogStore.confirm({
        title: '确认挂机目标',
        message: `最近拨号为 ${lastDialTarget.label}（${lastDialTarget.number}），确定挂断当前所选 ${target.label}（${target.number}）吗？`,
        confirmText: '挂断所选卡', danger: true
      })
      if (!ok || seq !== _sessionSeq || card !== dialSender.value) return
    }
    hangupTarget.value = target
    hangingUp.value = true
    hangupStatusText.value = `挂机请求下发中（目标：${target.label}）...`
    hangupStatusTone.value = 'info'
    try {
      const resp = await hangupDevice({ deviceId: sender.deviceId, slot: sender.slot, expected_instance_id: sender.instanceId, expected_number: sender.number })
      if (seq !== _sessionSeq) return
      const data = (resp && resp.data) || {}
      // 响应回显 device_id/slot 时以回显为准核对目标展示。
      const echoedId = data.device_id ?? data.deviceId
      const echoedSlot = data.slot
      const label =
        echoedId !== undefined && echoedId !== null
          ? senderLabel({ deviceId: echoedId, slot: echoedSlot ?? target.slot })
          : target.label
      if (label !== target.label) {
        hangupTarget.value = { deviceId: echoedId, slot: echoedSlot ?? target.slot, label }
      }
      const view = callStatusView(data, 'hangup', label)
      hangupStatusText.value = view.text
      hangupStatusTone.value = view.tone
      setNotice(view.text, view.tone)
    } catch (e) {
      if (seq !== _sessionSeq) return
      const unknown = isUnknownSmsError(e)
      hangupStatusText.value = unknown
        ? `挂机结果未知（目标：${target.label}），通话可能仍在进行，请核对后重试`
        : `挂机明确失败（目标：${target.label}），通话可能仍在进行：${apiErrorText(e, '挂机失败')}`
      hangupStatusTone.value = unknown ? 'warn' : 'err'
      setNotice(hangupStatusText.value, hangupStatusTone.value)
    } finally {
      if (seq === _sessionSeq) hangingUp.value = false
    }
  }

  return {
    commMode,
    fromSelected,
    dialSender,
    toPhone,
    content,
    dialPhone,
    ttsText,
    dialDuration,
    sending,
    dialing,
    checkingDialCard,
    hangingUp,
    smsPending,
    dialStatusText,
    dialStatusTone,
    hangupStatusText,
    hangupStatusTone,
    hangupTarget,
    send,
    sendAgain,
    dial,
    hangup
  }
}
