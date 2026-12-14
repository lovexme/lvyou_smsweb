// v1.2 C路：增强转发 API（预览 -> 确认 -> 逐台结果）。
// UI 必须走预览：preview 绑定设备集+instance 身份+payload 哈希，
// execute 带 preview_id 由后端校验确认集=执行集（409 需重新预览）。
// 字段名对齐后端 config_routes build_forward_form 的请求字段。
import { api } from './client'
import { apiErrorText } from './endpoints'

export { apiErrorText }

const T_NORMAL = { timeout: 30000 }
const T_BATCH = { timeout: 300000 }

// method 全分支字段定义：key=请求字段名，label=中文名，
// type: text|password|url（密钥 password 型、不回显），
// required 仅前端提示（后端允许空值下发清空，校验以 URL 合法性为主）。
export const FORWARD_METHODS = [
  { value: '0', label: '0 · 关闭转发', fields: [] },
  {
    value: '1',
    label: '1 · Bark',
    fields: [
      { key: 'deviceKey0', label: 'Bark 设备 Key 0', type: 'password' },
      { key: 'deviceKey1', label: 'Bark 设备 Key 1', type: 'password' },
      { key: 'deviceKey2', label: 'Bark 设备 Key 2', type: 'password' }
    ]
  },
  {
    value: '2',
    label: '2 · Bark（方式二）',
    fields: [
      { key: 'deviceKey0', label: 'Bark 设备 Key 0', type: 'password' },
      { key: 'deviceKey1', label: 'Bark 设备 Key 1', type: 'password' },
      { key: 'deviceKey2', label: 'Bark 设备 Key 2', type: 'password' }
    ]
  },
  {
    value: '8',
    label: '8 · SMTP 邮件',
    fields: [
      { key: 'smtpProvider', label: 'SMTP 服务商', type: 'text' },
      { key: 'smtpServer', label: 'SMTP 服务器', type: 'text' },
      { key: 'smtpPort', label: 'SMTP 端口', type: 'text', inputmode: 'numeric' },
      { key: 'smtpAccount', label: 'SMTP 账号', type: 'text' },
      { key: 'smtpPassword', label: 'SMTP 密码', type: 'password' },
      { key: 'smtpFromEmail', label: '发件邮箱', type: 'text' },
      { key: 'smtpToEmail', label: '收件邮箱', type: 'text' },
      { key: 'smtpEncryption', label: '加密方式', type: 'text' }
    ]
  },
  {
    value: '10',
    label: '10 · Webhook',
    fields: [
      { key: 'webhookUrl1', label: 'Webhook URL 1', type: 'url' },
      { key: 'webhookUrl2', label: 'Webhook URL 2', type: 'url' },
      { key: 'webhookUrl3', label: 'Webhook URL 3', type: 'url' }
    ]
  },
  {
    value: '11',
    label: '11 · Webhook（方式二）',
    fields: [
      { key: 'webhookUrl1', label: 'Webhook URL 1', type: 'url' },
      { key: 'webhookUrl2', label: 'Webhook URL 2', type: 'url' },
      { key: 'webhookUrl3', label: 'Webhook URL 3', type: 'url' }
    ]
  },
  {
    value: '16',
    label: '16 · Webhook（方式三）',
    fields: [
      { key: 'webhookUrl1', label: 'Webhook URL 1', type: 'url' },
      { key: 'webhookUrl2', label: 'Webhook URL 2', type: 'url' },
      { key: 'webhookUrl3', label: 'Webhook URL 3', type: 'url' }
    ]
  },
  {
    value: '13',
    label: '13 · Webhook + 签名',
    fields: [
      { key: 'webhookUrl1', label: 'Webhook URL 1', type: 'url' },
      { key: 'webhookUrl2', label: 'Webhook URL 2', type: 'url' },
      { key: 'webhookUrl3', label: 'Webhook URL 3', type: 'url' },
      { key: 'signKey1', label: '签名 Key 1', type: 'password' },
      { key: 'signKey2', label: '签名 Key 2', type: 'password' },
      { key: 'signKey3', label: '签名 Key 3', type: 'password' }
    ]
  },
  {
    value: '21',
    label: '21 · Server酱',
    fields: [{ key: 'sctSendKey', label: 'SendKey', type: 'password' }]
  },
  {
    value: '22',
    label: '22 · Server酱³',
    fields: [{ key: 'sc3ApiUrl', label: 'SC3 API URL', type: 'url' }]
  },
  {
    value: '30',
    label: '30 · PushPlus',
    fields: [
      { key: 'PPToken', label: 'PPToken', type: 'password' },
      { key: 'PPChannel', label: 'PPChannel', type: 'text' },
      { key: 'PPWebhook', label: 'PPWebhook', type: 'url' },
      { key: 'PPFriends', label: 'PPFriends', type: 'text' },
      { key: 'PPGroupId', label: 'PPGroupId', type: 'text' }
    ]
  },
  {
    value: '35',
    label: '35 · WxPusher',
    fields: [
      { key: 'WPappToken', label: 'appToken', type: 'password' },
      { key: 'WPUID', label: 'UID', type: 'text' },
      { key: 'WPTopicId', label: 'TopicId', type: 'text' }
    ]
  },
  {
    value: '90',
    label: '90 · 绿邮 API',
    fields: [{ key: 'lyApiUrl', label: '绿邮 API URL', type: 'url' }]
  },
  {
    value: '99',
    label: '99 · 基础转发',
    fields: [
      { key: 'forwardUrl', label: '转发地址 forwardUrl', type: 'url' },
      { key: 'notifyUrl', label: '通知地址 notifyUrl', type: 'url' }
    ]
  }
]

export function methodFields(method) {
  const found = FORWARD_METHODS.find((m) => m.value === String(method))
  return found ? found.fields : []
}

export function methodLabel(method) {
  const found = FORWARD_METHODS.find((m) => m.value === String(method))
  return found ? found.label : `方式 ${method}`
}

// URL 前端校验（与后端 validate_forward_url 同口径：空放行=清空，
// 非空须 http/https、含 host、无账号密码、无空白）。
export function validateForwardUrl(value) {
  const url = String(value || '').trim()
  if (!url) return ''
  if (/\s/.test(url)) return 'URL 不得包含空白字符'
  let parsed
  try {
    parsed = new URL(url)
  } catch {
    return 'URL 不合法'
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    return '仅支持 http/https'
  }
  if (parsed.username || parsed.password) return 'URL 不得包含账号密码'
  if (!parsed.hostname) return 'URL 缺少主机名'
  return ''
}

// 组装请求 payload：只带当前 method 分支字段，避免无关字段进绑定哈希。
export function buildForwardPayload(deviceIds, method, form) {
  const payload = {
    device_ids: [...(deviceIds || [])],
    forward_method: String(method)
  }
  for (const field of methodFields(method)) {
    payload[field.key] = String((form && form[field.key]) || '')
  }
  return payload
}

// POST /api/devices/batch/enhanced-forward/preview
// -> {preview_id, device_ids, count, expires, devices}
export async function previewEnhancedForward(payload) {
  const resp = await api.post(
    '/api/devices/batch/enhanced-forward/preview',
    payload,
    T_NORMAL
  )
  return resp.data || {}
}

// POST /api/devices/batch/enhanced-forward（带 preview_id）
// -> {ok, results:[{id,ip,ok,status:ok|failed|unconfirmed,...}], ...}
export async function executeEnhancedForward(payload, previewId) {
  // v5.2.1 P1-1：无 preview_id 不发请求（与弹窗按钮禁用双门）。
  if (!previewId || (typeof previewId === 'string' && !previewId.trim())) {
    throw new Error('增强转发必须先预览并带 preview_id 才能执行')
  }
  const resp = await api.post(
    '/api/devices/batch/enhanced-forward',
    { ...payload, preview_id: previewId },
    T_BATCH
  )
  return resp.data || {}
}
