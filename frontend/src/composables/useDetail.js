import { reactive, ref } from 'vue'

import {
  deleteWifi,
  fetchDeviceCard,
  fetchDeviceDetail,
  fetchDeviceStat,
  fetchHttpLogCount,
  fetchHttpLogEntry,
  fetchHttpLogSwitch,
  fetchWifiStore,
  pingDevice,
  restartDevice,
  restartSlot,
  saveDeviceSim
} from '../api/endpoints'
import { ensureOk, requireOk, errText, unwrap } from '../api/client'
import { useDevicesStore, useDialogStore } from '../stores'
import { isCurrentWifiSsid, wifiSsidOf, wifiStillPresent } from '../utils/v511'
import { useLoading } from './useLoading'
import { registerSessionReset } from '../utils/sessionReset'
import { useNotice } from './useNotice'

// 设备详情弹窗 + Top5 单台操作（frontend-deploy §6.2）：
// WiFi 已存列表/删除回读、整机/卡槽重启强确认、stat/card 手动拉取
// （禁列表轮询 stat）、ping 刷新派生状态、http-log 只读逐条查看。
// 单例状态供设备行动作与 DetailModal 共享；seq 守卫防异步结果写到
// 已切换/已关闭的另一台设备上。全部失败查 ok + catch，保留输入与
// 弹窗状态，不假成功（F7/§6.1）。
const showDetailModal = ref(false)
const deviceDetail = ref(null)
const statData = ref(null)
const statNote = ref('')
const statError = ref('')
const cardData = reactive({ 1: null, 2: null })
const cardError = reactive({ 1: '', 2: '' })
const logSwitch = ref(null)
const logCount = ref(null)
const logEntry = ref(null)
const logIndex = ref(0)
const logError = ref('')
const busy = reactive({
  wifi: false,
  restart: false,
  slot1: false,
  slot2: false,
  ping: false,
  stat: false,
  card1: false,
  card2: false,
  logMeta: false,
  logEntry: false
})

let detailSeq = 0

export function wifiSsid(item) {
  return wifiSsidOf(item)
}

// 当前连接热点判定：详情 current_wifi（v5.1.1 契约，可能在顶层或
// device 内）/旧 wifiName/ssid 字段，或列表项的连接标志。SSID
// 精确匹配大小写和首尾空格。
export function isCurrentWifi(item, device) {
  const ssid = wifiSsid(item)
  if (!ssid) return false
  if (item && typeof item === 'object' &&
      (item.current === true || item.connected === true ||
       item.is_current === true || item.active === true)) {
    return true
  }
  if (!device) return false
  const current =
    device.current_wifi || device.wifiName || device.ssid || device.currentSsid || ''
  return isCurrentWifiSsid(ssid, current)
}

function _resetTop5() {
  statData.value = null
  statNote.value = ''
  statError.value = ''
  cardData[1] = null
  cardData[2] = null
  cardError[1] = ''
  cardError[2] = ''
  logSwitch.value = null
  logCount.value = null
  logEntry.value = null
  logIndex.value = 0
  logError.value = ''
  Object.keys(busy).forEach(k => { busy[k] = false })
}

// P1-14 会话失效/登出统一清理：详情缓存（含号码/WiFi 列表）、
// stat/card/log 全部清并关弹窗；detailSeq++ 使在途响应作废，
// 不得在重登后写回旧会话数据。
export function resetDetailSession() {
  detailSeq++
  showDetailModal.value = false
  deviceDetail.value = null
  _resetTop5()
}
registerSessionReset(resetDetailSession)

export function useDetail() {
  const loading = useLoading()
  const { setNotice } = useNotice()
  const devicesStore = useDevicesStore()
  const dialog = useDialogStore()

  function currentId() {
    return deviceDetail.value && deviceDetail.value.device && deviceDetail.value.device.id
  }

  function _data(resp, fallback) {
    return requireOk(unwrap(resp), fallback)
  }

  function _identityError() {
    const error = new Error('设备身份已变化或无法确认，请重新打开设备详情。')
    error.identityMismatch = true
    return error
  }

  function _detailError(e, fallback) {
    return e?.identityMismatch ? e.message : errText(e, fallback)
  }

  function _boundData(resp, fallback, expected, id) {
    const data = _data(resp, fallback)
    if (!expected || data.instance_id !== expected || Number(data.deviceId) !== Number(id)) throw _identityError()
    return data
  }

  function _touchDerived(data) {
    const device = deviceDetail.value && deviceDetail.value.device
    if (!device || !data) return
    if (data.status) device.status = data.status
    if (data.lastSeen) device.lastSeen = data.lastSeen
  }

  async function showDetail(device) {
    const seq = ++detailSeq
    const expected = device.instance_id
    // Clear the prior modal before a request for another registration, so
    // old actions cannot be dispatched while the new identity is loading.
    showDetailModal.value = false
    deviceDetail.value = null
    _resetTop5()
    loading.value = true
    try {
      const data = ensureOk(unwrap(await fetchDeviceDetail(device.id, expected)), '获取详情失败')
      if (seq !== detailSeq) return
      if (!data?.device?.instance_id || Number(data.device.id) !== Number(device.id) ||
          (expected && expected !== data.device.instance_id)) throw _identityError()
      if (!Array.isArray(data.wifilist)) throw new Error('设备详情响应不完整')
      deviceDetail.value = data
      showDetailModal.value = true
    } catch (e) {
      if (seq === detailSeq) setNotice(_detailError(e, '获取详情失败'), 'err')
    } finally {
      if (seq === detailSeq) loading.value = false
    }
  }

  function closeDetailModal() {
    detailSeq++
    showDetailModal.value = false
    deviceDetail.value = null
    _resetTop5()
    loading.value = false
  }

  async function saveSimSingle() {
    const id = currentId()
    if (!id || loading.value) return
    const instance = deviceDetail.value.device.instance_id
    if (!instance) {
      setNotice('缺少设备身份，请重新打开设备详情。', 'warn')
      return
    }
    const seq = detailSeq
    loading.value = true
    try {
      const payload = {
        expected_instance_id: instance,
        sim1: deviceDetail.value.device.sim1number || '',
        sim2: deviceDetail.value.device.sim2number || ''
      }
      _data(await saveDeviceSim(id, payload), '保存失败')
      if (seq !== detailSeq) return
      setNotice('已保存卡号', 'ok')
      await devicesStore.refresh()
    } catch (e) {
      if (seq === detailSeq) setNotice(_detailError(e, '保存失败'), 'err')
    } finally {
      if (seq === detailSeq) loading.value = false
    }
  }

  function updateDetailSim(field, value) {
    if (deviceDetail.value && deviceDetail.value.device) {
      deviceDetail.value.device[field] = value
    }
  }

  // WiFi 回读：成功以服务端列表为准；失败置 wifi_error 且保留旧列表，
  // 不本地假删/假清空。返回是否回读成功。
  async function refreshWifi() {
    const id = currentId()
    if (!id || busy.wifi) return false
    const seq = detailSeq
    busy.wifi = true
    try {
      const expected = deviceDetail.value.device.instance_id
      const data = _boundData(await fetchWifiStore(id, expected), 'WiFi 列表拉取失败', expected, id)
      if (seq !== detailSeq || !deviceDetail.value) return false
      if (!Array.isArray(data.wifilist)) throw new Error('WiFi 列表响应不完整')
      deviceDetail.value.wifilist = data.wifilist
      delete deviceDetail.value.wifi_error
      return true
    } catch (e) {
      if (seq === detailSeq && deviceDetail.value) {
        deviceDetail.value.wifi_error = _detailError(e, 'WiFi 列表拉取失败')
      }
      return false
    } finally {
      if (seq === detailSeq) busy.wifi = false
    }
  }

  async function deleteWifiAction(item) {
    const id = currentId()
    const ssid = wifiSsid(item)
    if (!id || !ssid || busy.wifi) return
    const device = {
      ...deviceDetail.value.device,
      current_wifi:
        deviceDetail.value.current_wifi ||
        (deviceDetail.value.device && deviceDetail.value.device.current_wifi)
    }
    const seq = detailSeq
    const expected = device.instance_id
    if (!expected?.trim()) {
      setNotice('缺少设备身份，请重新打开设备详情。', 'warn')
      return
    }
    const current = isCurrentWifi(item, device)
    const ok = await dialog.confirm({
      title: current ? '删除当前连接的 WiFi？' : '删除已存 WiFi？',
      message: current
        ? `「${ssid}」是设备当前连接的热点。删除后现有连接可能暂时保持，但设备重启或断线后将无法自动重连，可能需要到现场重新配网。确定删除？`
        : `确定从设备删除已存 WiFi「${ssid}」？删除后设备将不再自动连接该热点。`,
      confirmText: '确认删除',
      cancelText: '取消',
      danger: true
    })
    if (!ok || seq !== detailSeq || busy.wifi) return
    if (currentId() !== id || deviceDetail.value?.device?.instance_id !== expected) {
      setNotice('设备已变化，请重新打开设备详情。', 'warn')
      return
    }
    busy.wifi = true
    try {
      _data(await deleteWifi(id, ssid, expected), '删除 WiFi 失败')
    } catch (e) {
      // v5.5.8 后端 wifi_delete 未确认（unconfirmed/unknown）改返 502：
      // 先提示 warn，再继续执行下方 refreshWifi() 回读核对，避免界面残留过期 WiFi 列表。
      const d = e?.response?.data || e?.data
      if (d?.not_dispatched === true) {
        if (seq !== detailSeq) return
        busy.wifi = false
        await refreshWifi()
        if (seq === detailSeq) setNotice(errText(e, '删除未下发，请刷新后确认目标'), 'warn')
        return
      }
      if (d?.unconfirmed || d?.status === 'unconfirmed' || d?.status === 'unknown') {
        if (seq === detailSeq) setNotice(errText(e, '删除 WiFi 失败'), 'warn')
      } else {
        if (seq === detailSeq) setNotice(errText(e, '删除 WiFi 失败'), 'err')
        if (seq === detailSeq) busy.wifi = false
        return
      }
    }
    if (seq !== detailSeq) return
    busy.wifi = false
    // 删除后回读核对（复核 07）：目标仍在列表中则提示未确认、
    // 不报已删除。SSID 需精确匹配（见 utils/v511.js wifiStillPresent）。
    const reread = await refreshWifi()
    if (seq !== detailSeq) return
    if (!reread) {
      setNotice('删除命令已下发，但回读列表失败，删除结果未确认', 'warn')
    } else if (wifiStillPresent(deviceDetail.value.wifilist, ssid)) {
      setNotice(
        `删除未确认：回读列表中仍有 WiFi「${ssid}」，未报已删除，请核对设备后重试`,
        'warn'
      )
    } else {
      setNotice(`已删除 WiFi「${ssid}」（回读确认已不在列表中）`, 'ok')
    }
  }

  async function restartDeviceAction() {
    const id = currentId()
    if (!id || busy.restart) return
    const device = deviceDetail.value.device
    const expected = device.instance_id
    if (!expected) {
      setNotice('缺少设备身份，请重新打开设备详情。', 'warn')
      return
    }
    const seq = detailSeq
    const ok = await dialog.confirm({
      title: '整机重启？',
      message: `确定重启设备 ${device.alias || device.devId || id}（${device.ip || ''}）？` +
        '重启期间设备离线，通话与短信中断。命令下发不等于已恢复，恢复需稍后 Ping 确认。',
      confirmText: '确认重启',
      cancelText: '取消',
      danger: true
    })
    if (!ok || seq !== detailSeq || busy.restart) return
    busy.restart = true
    try {
      _data(await restartDevice(id, expected), '重启命令下发失败')
      if (seq === detailSeq) {
        setNotice('重启命令已下发，请稍后用 Ping 确认恢复', 'ok')
      }
    } catch (e) {
      if (seq === detailSeq) setNotice(errText(e, '重启命令下发失败'), 'err')
    } finally {
      if (seq === detailSeq) busy.restart = false
    }
  }

  async function restartSlotAction(slot) {
    const id = currentId()
    const key = slot === 2 ? 'slot2' : 'slot1'
    if (!id || (slot !== 1 && slot !== 2) || busy[key]) return
    const expected = deviceDetail.value.device.instance_id
    if (!expected) {
      setNotice('缺少设备身份，请重新打开设备详情。', 'warn')
      return
    }
    const seq = detailSeq
    const ok = await dialog.confirm({
      title: `重启卡槽 ${slot}？`,
      message: `确定重启卡槽 ${slot}？该卡将短暂断网/重新注册，通话与短信可能中断。` +
        '命令下发不等于已恢复。',
      confirmText: '确认重启',
      cancelText: '取消',
      danger: true
    })
    if (!ok || seq !== detailSeq || busy[key]) return
    busy[key] = true
    try {
      _data(await restartSlot(id, slot, expected), '卡槽重启命令下发失败')
      if (seq === detailSeq) {
        setNotice(`卡槽 ${slot} 重启命令已下发`, 'ok')
      }
    } catch (e) {
      if (seq === detailSeq) setNotice(errText(e, '卡槽重启命令下发失败'), 'err')
    } finally {
      if (seq === detailSeq) busy[key] = false
    }
  }

  async function pingAction() {
    const id = currentId()
    if (!id || busy.ping) return
    const seq = detailSeq
    busy.ping = true
    try {
      const expected = deviceDetail.value.device.instance_id
      const data = _boundData(await pingDevice(id, expected), 'Ping 失败', expected, id)
      if (seq !== detailSeq) return
      _touchDerived(data)
      const verified = data.status === 'online' && data.identity_verified === true
      setNotice(verified ? 'Ping 成功，设备在线且硬件身份已核实' : 'Ping 可达，硬件身份未核实', verified ? 'ok' : 'warn')
      // 同步列表派生状态（lastSeen 300s 窗口由后端派生）
      await devicesStore.refresh()
    } catch (e) {
      // 失败不翻绿、也不假装离线定论，保留原状态并明确提示
      if (seq === detailSeq) setNotice(_detailError(e, 'Ping 失败，设备可能不在线'), 'err')
    } finally {
      if (seq === detailSeq) busy.ping = false
    }
  }

  // stat 只在打开单台详情后手动拉取，禁止对列表逐台轮询（§6.2）
  async function loadStat() {
    const id = currentId()
    if (!id || busy.stat) return
    const seq = detailSeq
    busy.stat = true
    statError.value = ''
    try {
      const expected = deviceDetail.value.device.instance_id
      const data = _boundData(await fetchDeviceStat(id, expected), '获取设备状态失败', expected, id)
      if (seq !== detailSeq) return
      statData.value = data.stat !== undefined ? data.stat : data
      statNote.value = data.design_note || ''
      _touchDerived(data)
    } catch (e) {
      if (seq === detailSeq) {
        statData.value = null
        statError.value = _detailError(e, '获取设备状态失败')
      }
    } finally {
      if (seq === detailSeq) busy.stat = false
    }
  }

  async function loadCard(slot) {
    const id = currentId()
    const key = slot === 2 ? 'card2' : 'card1'
    if (!id || busy[key]) return
    const seq = detailSeq
    busy[key] = true
    cardError[slot] = ''
    try {
      const expected = deviceDetail.value.device.instance_id
      const data = _boundData(await fetchDeviceCard(id, slot, expected), '获取卡信息失败', expected, id)
      if (seq !== detailSeq) return
      // ICCID/IMSI 后端已脱敏，原样展示不还原、不缓存全文
      cardData[slot] = data.card !== undefined ? data.card : data
      _touchDerived(data)
    } catch (e) {
      if (seq === detailSeq) {
        cardData[slot] = null
        cardError[slot] = _detailError(e, '获取卡信息失败')
      }
    } finally {
      if (seq === detailSeq) busy[key] = false
    }
  }

  // http-log 只读：switch/count 先行，index 逐条；无清空入口（不做清单）
  async function loadLogMeta() {
    const id = currentId()
    if (!id || busy.logMeta) return
    const seq = detailSeq
    busy.logMeta = true
    logError.value = ''
    try {
      const expected = deviceDetail.value.device.instance_id
      const [switchResp, countResp] = await Promise.all([
        fetchHttpLogSwitch(id, expected),
        fetchHttpLogCount(id, expected)
      ])
      if (seq !== detailSeq) return
      const switchData = _boundData(switchResp, '获取日志开关失败', expected, id)
      const countData = _boundData(countResp, '获取日志条数失败', expected, id)
      logSwitch.value = switchData.value !== undefined ? switchData.value : switchData
      logCount.value = countData.count !== undefined ? countData.count : countData
    } catch (e) {
      if (seq === detailSeq) {
        logSwitch.value = null
        logCount.value = null
        logError.value = _detailError(e, '获取 HTTP 日志信息失败')
      }
    } finally {
      if (seq === detailSeq) busy.logMeta = false
    }
  }

  async function loadLogEntry(index) {
    const id = currentId()
    if (!id || busy.logEntry) return
    const idx = Number(index !== undefined ? index : logIndex.value)
    if (!Number.isInteger(idx) || idx < 0) {
      logError.value = 'index 必须是非负整数'
      return
    }
    logIndex.value = idx
    const seq = detailSeq
    busy.logEntry = true
    logError.value = ''
    try {
      const expected = deviceDetail.value.device.instance_id
      const data = _boundData(await fetchHttpLogEntry(id, idx, 'err', expected), '获取日志条目失败', expected, id)
      if (seq !== detailSeq) return
      logEntry.value = data.entry !== undefined ? data.entry : data
    } catch (e) {
      if (seq === detailSeq) {
        // 越界/失败展示 detail，不留旧条目冒充当前 index
        logEntry.value = null
        logError.value = _detailError(e, '获取日志条目失败')
      }
    } finally {
      if (seq === detailSeq) busy.logEntry = false
    }
  }

  return {
    showDetailModal,
    deviceDetail,
    statData,
    statNote,
    statError,
    cardData,
    cardError,
    logSwitch,
    logCount,
    logEntry,
    logIndex,
    logError,
    busy,
    showDetail,
    closeDetailModal,
    saveSimSingle,
    updateDetailSim,
    refreshWifi,
    deleteWifiAction,
    restartDeviceAction,
    restartSlotAction,
    pingAction,
    loadStat,
    loadCard,
    loadLogMeta,
    loadLogEntry
  }
}
