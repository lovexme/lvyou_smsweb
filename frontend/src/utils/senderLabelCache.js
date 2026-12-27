import { reactive } from 'vue'

import { registerSessionReset } from './sessionReset'

// 发送卡 value("deviceId|slot|number|instance_id") -> label 的跨实例缓存：短信/拨号两个
// SenderSelect 共用同一选中值，服务端搜索结果未包含已选卡时仍能
// 显示号码标签，而不是退化成空白。
export const senderLabelCache = reactive(new Map())

export function rememberSenderLabel(value, label) {
  if (value && label) senderLabelCache.set(String(value), String(label))
}

// P1-14：号码标签缓存随会话清理，防跨账号残留号码。
export function resetSenderLabelCache() {
  senderLabelCache.clear()
}
registerSessionReset(resetSenderLabelCache)

export function senderLabelOf(value) {
  return senderLabelCache.get(String(value || '')) || ''
}
