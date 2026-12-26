// API 客户端：与 Rust 后端实际路由逐条对齐（docs/contract.md §1/§7/§8、
// docs/frontend-deploy.md §2.4/§6/§7）。原则：原版函数名/返回形态保留
// （多数返回 axios response，调用方读 .data；分页函数返回映射后的信封），
// 阶段1 Top5 / 阶段2 新增路由在此补齐。失败一律真实状态码 + {detail}，
// 调用方必须查 ok 字段、不得假成功。
import { api } from './client'
import { withConfirm } from '../utils/v521'
import { validateRequestedPage, isId } from '../utils/responseContracts'

// 阶段2：全部批量端点上限统一 64 台（删除/WiFi/SIM/转发/配置/OTA/重启）。
export const BATCH_MAX = 64

// 原版 axios 无 timeout，请求可无限挂（frontend-deploy §2.4 修复项）。
// 普通请求 30s；批量下发（64 台并发错峰 + 回读验证）放宽到 300s，
// 避免前端先超时报失败、后端却已执行（假失败比慢更危险）。
const T_NORMAL = { timeout: 30000 }
const T_COMM = { timeout: 60000 }
const T_BATCH = { timeout: 300000 }

// 错误文案归一化：后端 detail 可能是字符串（现行契约）或数组/对象
// （旧版 422 形态），不得把 JSON 数组直接弹给用户。超时单独说明
// 「结果未确认」，与明确失败区分。
export function apiErrorText(e, fallback = '操作失败') {
  if (e && (e.code === 'ECONNABORTED' || /timeout/i.test(e.message || ''))) {
    return '请求超时，结果未确认，请刷新核对后再决定是否重试'
  }
  const detail = e && e.response && e.response.data && e.response.data.detail
  if (typeof detail === 'string' && detail) return detail
  if (Array.isArray(detail) && detail.length) {
    const msgs = detail
      .map(d => (d && typeof d === 'object' ? d.msg || d.message : String(d)))
      .filter(Boolean)
    if (msgs.length) return msgs.join('；')
  }
  const err = e && e.response && e.response.data && e.response.data.error
  if (typeof err === 'string' && err) return err
  if (e && e.response && e.response.status) {
    return `${fallback}（HTTP ${e.response.status}）`
  }
  if (e && !e.response && e.message && /network/i.test(e.message)) {
    return '网络连接失败，请检查服务是否在线'
  }
  return (e && e.message) || fallback
}

// ---------- 鉴权 ----------

// 单管理员密码登录；身份由服务端确定，密码原样传输。
export async function loginApi(password) {
  const response = await api.post('/api/login', { password }, T_NORMAL)
  return response.data || {}
}

export function logoutApi(generation) {
  return api.post('/api/logout', undefined, generation ? { ...T_NORMAL, headers: { 'X-Session-Generation': generation } } : T_NORMAL)
}

export function meApi() {
  return api.get('/api/me', T_NORMAL)
}

export function healthApi() {
  return api.get('/api/health', T_NORMAL)
}

// 改密：成功后后端吊销全部会话并清 cookie，调用方须跳登录页重登。
// 接受 (currentPassword, newPassword) 或 ({current_password, new_password})。
export function changePasswordApi(currentPassword, newPassword) {
  const payload =
    currentPassword && typeof currentPassword === 'object'
      ? {
          current_password: currentPassword.current_password ?? currentPassword.currentPassword,
          new_password: currentPassword.new_password ?? currentPassword.newPassword
        }
      : { current_password: currentPassword, new_password: newPassword }
  return api.post('/api/change-password', payload, T_NORMAL)
}

// ---------- 设备列表 / 号码 / 分组 ----------

function _pageParams({ page = 1, pageSize = 100, q = '', group = '', keyword = '' } = {}) {
  const params = {
    page: Math.max(1, Math.floor(Number(page)) || 1),
    // 后端 page_size 1-1000，越界 400；前端先钳制避免整页报错。
    page_size: Math.min(1000, Math.max(1, Math.floor(Number(pageSize)) || 100))
  }
  if (q) params.q = q
  // v5.1.1 发送卡选择器服务端搜索走 keyword（号码 API 搜索分页），
  // 不再一次取前 1000 个号码到前端过滤。q 同值并行发送，兼容只认
  // q 的旧号码搜索实现（两者同词，交集不收窄结果）。
  if (keyword) {
    params.keyword = keyword
    if (!q) params.q = keyword
  }
  if (group && group !== 'all') params.group = group
  return params
}

export async function fetchDevicesPage(options = {}) {
  const params = _pageParams(options)
  const resp = await api.get('/api/devices', { params, ...T_NORMAL })
  const data = validateRequestedPage(resp.data, params, r => isId(r.id))
  return {
    items: data.items,
    total: data.total,
    onlineCount: data.online_count || 0,
    offlineCount: data.offline_count || 0,
    page: data.page || params.page,
    pageSize: data.page_size || params.page_size,
    pages: data.pages || 0
  }
}

export async function fetchNumbersPage(options = {}) {
  const params = _pageParams(options)
  const resp = await api.get('/api/numbers', { params, ...T_NORMAL })
  const data = validateRequestedPage(resp.data, params, r => isId(r.deviceId))
  return {
    items: data.items,
    total: data.total,
    page: data.page || params.page,
    pageSize: data.page_size || params.page_size,
    pages: data.pages || 0
  }
}

// 不再吞错回 [] 冒充「无分组」；调用方决定降级策略并提示。
export async function fetchDeviceGroups() {
  const resp = await api.get('/api/devices/groups', T_NORMAL)
  return (resp.data && resp.data.items) || []
}

export function fetchDeviceDetail(deviceId, expectedInstanceId) {
  return api.get('/api/devices/' + encodeURIComponent(deviceId) + '/detail', { ...T_COMM, params: { expected_instance_id: expectedInstanceId } })
}

export function setDeviceAlias(deviceId, alias, expectedInstanceId) {
  return api.post('/api/devices/' + encodeURIComponent(deviceId) + '/alias', { alias, expected_instance_id: expectedInstanceId }, T_NORMAL)
}

export function setDeviceGroup(deviceId, group, expectedInstanceId) {
  return api.post('/api/devices/' + encodeURIComponent(deviceId) + '/group', { group, expected_instance_id: expectedInstanceId }, T_NORMAL)
}

export function deleteDeviceById(deviceId, expectedInstanceId) {
  return api.delete('/api/devices/' + encodeURIComponent(deviceId), {
    ...T_NORMAL,
    params: { expected_instance_id: expectedInstanceId }
  })
}

// 响应 {ok, deleted, results:[{id,ip,ok,error?}]}，缺失 id 显式失败。
// v5.2.1 P1-1：调用方必须先经确认弹窗（useDeviceActions
// batchDeleteSelected 快照确认集）；此处带 confirm:true，后端
// 无 confirm 整批 400。
export function batchDeleteDevices(deviceIds, expectedInstances) {
  return api.post(
    '/api/devices/batch/delete',
    withConfirm({ device_ids: deviceIds, expected_instances: expectedInstances }),
    T_BATCH
  )
}

// ---------- 扫描 ----------

// payload 可选 {cidr, group, user, password}；空对象 = 自动猜网段。
// 公网/IPv6/超大网段后端 400，detail 直接展示。响应 {ok, scanId, cidr, total}。
export function startScan(payload = {}) {
  return api.post('/api/scan/start', payload, T_NORMAL)
}

// 响应含真实计数 total/probed/found/failed（+ scanned/total_ips 兼容字段）、
// status: running|done|cancelled|error、progress、cidr、devices。
export function getActiveScan() {
  return api.get('/api/scan/active', T_NORMAL)
}

export function getScanStatus(scanId) {
  return api.get('/api/scan/status/' + encodeURIComponent(scanId), T_NORMAL)
}

export function cancelScan(scanId) {
  return api.post('/api/scan/cancel/' + encodeURIComponent(scanId), undefined, T_NORMAL)
}

// ---------- 短信 / 拨号 / 挂机 ----------

// payload {deviceId, slot, phone, content, client_request_id}。
// client_request_id 由调用方生成 UUID 防重复下发（同 id 重放原结果）。
export function sendSms(payload) {
  return api.post('/api/sms/send-direct', payload, T_COMM)
}

// payload {deviceId, slot, phone, tts, duration, tts_times, tts_pause, after_action}
// 响应契约 v5.1.1：{ok, status: accepted|completed|failed|unknown,
// device_type, device_code}；accepted=已受理等待确认，不得报完成。
export function dialDevice(payload) {
  return api.post('/api/tel/dial', payload, T_COMM)
}

// 挂机是止损动作，无 confirm。响应同拨号 status 契约，并带
// device_id/slot 回显目标。接受 hangupDevice(deviceId, slot)
// 或 hangupDevice({deviceId, slot})；slot 缺省后端按 1 处理，拨号页应传实际 slot。
export function hangupDevice(deviceId, slot) {
  const payload =
    deviceId && typeof deviceId === 'object'
      ? { deviceId: deviceId.deviceId, slot: deviceId.slot, expected_instance_id: deviceId.expected_instance_id, expected_number: deviceId.expected_number }
      : { deviceId, slot }
  if (payload.slot === undefined || payload.slot === null) delete payload.slot
  return api.post('/api/tel/hangup', payload, T_COMM)
}

// ---------- 批量 WiFi（preview_id 快照绑定） ----------

// payload {device_ids, ssid, pwd}；响应含 preview_id，执行必须回传且
// device_ids/ssid/pwd 与预览确认集完全一致，否则 400。密码不 trim。
export function previewWifiBatch(payload) {
  return api.post('/api/devices/batch/wifi/preview', payload, T_BATCH)
}

// payload {device_ids, ssid, pwd, preview_id}；逐台 results 含 verified。
export function applyWifiBatch(payload) {
  return api.post('/api/devices/batch/wifi', payload, T_BATCH)
}

// ---------- SIM（单台 / 批量） ----------

export function saveDeviceSim(deviceId, payload) {
  return api.post('/api/devices/' + encodeURIComponent(deviceId) + '/sim', payload, T_COMM)
}

// 接受 batchSimDevices(deviceIds, sim1, sim2) 或 ({device_ids, sim1, sim2})。
// v5.2.1 P1-1：调用方必须先经 SIM 弹窗确认（「确认配置 N 台」，
// 清空号码另有强确认）；此处统一带 confirm:true（对象形态亦然，
// 覆盖任何传入的 confirm:false），后端无 confirm 整批 400。
export function batchSimDevices(deviceIds, sim1, sim2) {
  const payload =
    deviceIds && !Array.isArray(deviceIds) && typeof deviceIds === 'object'
      ? deviceIds
      : { device_ids: deviceIds, sim1: sim1 || '', sim2: sim2 || '' }
  return api.post('/api/devices/batch/sim', withConfirm(payload), T_BATCH)
}

// ---------- 转发（基础 / 增强） ----------

// 基础转发（method 99）：接受 (deviceIds, forwardUrl, notifyUrl) 或 payload 对象。
// v5.2.1 P1-1：调用方必须先经转发弹窗确认（「确认配置 N 台」）；
// 此处统一带 confirm:true，后端无 confirm 整批 400、设备零请求。
export function batchForwardDevices(deviceIds, forwardUrl, notifyUrl) {
  const payload =
    deviceIds && !Array.isArray(deviceIds) && typeof deviceIds === 'object'
      ? deviceIds
      : { device_ids: deviceIds, forwardUrl: forwardUrl || '', notifyUrl: notifyUrl || '' }
  return api.post('/api/devices/batch/forward', withConfirm(payload), T_BATCH)
}

// 增强转发：payload {device_ids, forward_method, ...}，字段集见契约 §1 #21。
// v5.2.1 P1-1：必须先预览，payload 须带非空 preview_id；无预览
// 直接拒绝且不发请求（后端亦强制）。正常 UI 走
// api/enhancedForward.js 的 preview/execute 两段式。
export function batchEnhancedForwardDevices(payload) {
  const previewId = payload && payload.preview_id
  if (!previewId || (typeof previewId === 'string' && !previewId.trim())) {
    return Promise.reject(new Error('增强转发必须先预览并带 preview_id 才能执行'))
  }
  return api.post('/api/devices/batch/enhanced-forward', payload, T_BATCH)
}

// ---------- 批量配置（preview_id 快照绑定） ----------

// 默认打码返回（redacted:true）；reveal 必须同时 confirm:true（强确认+审计）。
// 接受 readDeviceConfigs(ids) / (ids, {reveal, confirm}) / ({device_ids, ...})。
export function readDeviceConfigs(deviceIds, options = {}) {
  const payload =
    deviceIds && !Array.isArray(deviceIds) && typeof deviceIds === 'object'
      ? { ...deviceIds }
      : { device_ids: deviceIds }
  if (options && options.reveal) {
    payload.reveal = true
    payload.confirm = options.confirm === true
  }
  return api.post('/api/devices/batch/config/read', payload, T_BATCH)
}

// payload {device_ids, pattern, replacement, flags}；响应 {preview_id, previews}，
// previews 的 original/replaced 已打码。
export function previewDeviceConfig(payload) {
  return api.post('/api/devices/batch/config/preview', payload, T_BATCH)
}

export function previewConfigPreset(deviceIds, preset = 'clean_message_templates') {
  const payload =
    deviceIds && !Array.isArray(deviceIds) && typeof deviceIds === 'object'
      ? deviceIds
      : { device_ids: deviceIds, preset }
  return api.post('/api/devices/batch/config/preset/preview', payload, T_BATCH)
}

// payload 必须含 preview_id 且与预览快照一致（不一致 409）；
// results 逐台含 changed/rollback/rolled_back/snapshot_id，不得只看 HTTP 200。
export function writeDeviceConfig(payload) {
  return api.post('/api/devices/batch/config/write', payload, T_BATCH)
}

// 接受 writeConfigPreset(ids, preset, previewId) 或 payload 对象（含 preview_id）。
export function writeConfigPreset(deviceIds, preset, previewId) {
  const payload =
    deviceIds && !Array.isArray(deviceIds) && typeof deviceIds === 'object'
      ? deviceIds
      : { device_ids: deviceIds, preset, preview_id: previewId }
  return api.post('/api/devices/batch/config/preset/write', payload, T_BATCH)
}

// ---------- OTA ----------

export function checkOtaBatch(deviceIds, expectedInstances) {
  return api.post('/api/devices/batch/ota/check', { device_ids: deviceIds, expected_instances: expectedInstances }, T_BATCH)
}

// 调用方必须先经用户确认弹窗；此处带 confirm:true（后端无 confirm 整批 400）。
// results status: upgraded|latest|pending|unknown|error，pending/unknown
// 表示未确认，不得显示成功或失败定论。
export function upgradeOtaBatch(deviceIds, expectedVersions, expectedInstances) {
  return api.post(
    '/api/devices/batch/ota/upgrade',
    { device_ids: deviceIds, confirm: true, expected_versions: expectedVersions, expected_instances: expectedInstances },
    T_BATCH
  )
}

export function resolveOtaPending(payload) {
  return api.post('/api/devices/batch/ota/resolve', { ...payload, confirm: true }, T_BATCH)
}

// ---------- Top5：WiFi 回读/删除、重启、stat/card/ping、http-log ----------

// 已存 WiFi 列表（无密码明文）：{ok, deviceId, wifilist}
export function fetchWifiStore(deviceId, expectedInstanceId) {
  return api.get('/api/devices/' + encodeURIComponent(deviceId) + '/wifi/store', { ...T_COMM, params: { expected_instance_id: expectedInstanceId } })
}

// 调用方必须先强确认（删当前热点会失联）；此处带 confirm:true。
export function deleteWifi(deviceId, ssid, expectedInstanceId) {
  return api.post(
    '/api/devices/' + encodeURIComponent(deviceId) + '/wifi/delete',
    { ssid, confirm: true, expected_instance_id: expectedInstanceId },
    T_COMM
  )
}

// 以下重启类：调用方必须先经确认弹窗（批量含台数、确认集=执行集），
// 此处带 confirm:true。成功语义为「命令已下发」，不宣称设备已恢复。
export function restartDevice(deviceId, expectedInstanceId) {
  return api.post(
    '/api/devices/' + encodeURIComponent(deviceId) + '/restart',
    { confirm: true, expected_instance_id: expectedInstanceId },
    T_COMM
  )
}

export function batchRestartDevices(deviceIds, expectedInstances) {
  return api.post(
    '/api/devices/batch/restart',
    { device_ids: deviceIds, expected_instances: expectedInstances, confirm: true },
    T_BATCH
  )
}

export function restartSlot(deviceId, slot, expectedInstanceId) {
  return api.post(
    '/api/devices/' + encodeURIComponent(deviceId) + '/slot/' + encodeURIComponent(slot) + '/restart',
    { confirm: true, slot, expected_instance_id: expectedInstanceId },
    T_COMM
  )
}

export function batchRestartSlot(deviceIds, slot, expectedInstances) {
  return api.post(
    '/api/devices/batch/slot-restart',
    { device_ids: deviceIds, expected_instances: expectedInstances, slot, confirm: true },
    T_BATCH
  )
}

// 单台排障入口，禁止对列表逐台轮询 stat。
export function fetchDeviceStat(deviceId, expectedInstanceId) {
  return api.get('/api/devices/' + encodeURIComponent(deviceId) + '/stat', { ...T_COMM, params: { expected_instance_id: expectedInstanceId } })
}

// ICCID/IMSI 后端已脱敏，原样展示。
export function fetchDeviceCard(deviceId, slot = 1, expectedInstanceId) {
  return api.get('/api/devices/' + encodeURIComponent(deviceId) + '/card', {
    params: { slot, expected_instance_id: expectedInstanceId },
    ...T_COMM
  })
}

// 成功 touch lastSeen 并返回派生 status；失败真实状态码且不翻绿。
export function pingDevice(deviceId, expectedInstanceId) {
  return api.post('/api/devices/' + encodeURIComponent(deviceId) + '/ping', expectedInstanceId ? { expected_instance_id: expectedInstanceId } : undefined, T_COMM)
}

// HTTP 日志只读三件套（脱敏+审计；无清空入口）。
export function fetchHttpLogSwitch(deviceId, expectedInstanceId) {
  return api.get('/api/devices/' + encodeURIComponent(deviceId) + '/http-log/switch', { ...T_COMM, params: { expected_instance_id: expectedInstanceId } })
}

export function fetchHttpLogCount(deviceId, expectedInstanceId) {
  return api.get('/api/devices/' + encodeURIComponent(deviceId) + '/http-log/count', { ...T_COMM, params: { expected_instance_id: expectedInstanceId } })
}

// kind: 'ok' | 'err'（缺省 err）；index 0..99999。
export function fetchHttpLogEntry(deviceId, index, kind = 'err', expectedInstanceId) {
  return api.get(
    '/api/devices/' + encodeURIComponent(deviceId) + '/http-log/' + encodeURIComponent(index),
    { params: { kind, expected_instance_id: expectedInstanceId }, ...T_COMM }
  )
}

// ---------- 审计 ----------

// {page, pageSize, action, deviceId} -> 分页信封 {items,total,page,page_size,pages}，
// items: {id, ts, action, device_id, ip, detail, user}，新→旧。
export function fetchAudit({ page = 1, pageSize = 50, action = '', deviceId } = {}) {
  const params = {
    page: Math.max(1, Math.floor(Number(page)) || 1),
    page_size: Math.min(200, Math.max(1, Math.floor(Number(pageSize)) || 50))
  }
  if (action) params.action = action
  if (deviceId !== undefined && deviceId !== null && deviceId !== '') {
    params.device_id = deviceId
  }
  return api.get('/api/audit', { params, ...T_NORMAL })
}
