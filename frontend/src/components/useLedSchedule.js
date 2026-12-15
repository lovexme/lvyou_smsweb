import { computed, reactive } from 'vue'

const hhmm = /^(?:[01]\d|2[0-3]):[0-5]\d$/
function valid({ start, end }) {
  return [start, end].every(t => typeof t === 'string' && hhmm.test(t))
}

export function describe({ start, end }) {
  if (!valid({ start, end })) return '请选择完整时间'
  if (start === '00:00' && end === start) return '每天午夜仍会熄灯 1 分钟'
  return start + ' 至 ' + (start > end ? '次日 ' : '') + end
}

export function ledSchedule(device, api, confirm, errText) {
  const url = '/api/devices/' + device.id + '/led'
  const instance = device.instance_id || device.instanceId
  const state = reactive({ current: null, start: '', end: '', busy: '', error: '', message: '' })
  const changed = computed(() => state.current &&
    (state.current.start !== state.start || state.current.end !== state.end))
  const canSave = computed(() => !state.busy && changed.value && valid(state))
  let closed = false

  async function request(write = false) {
    if (closed || state.busy || (write && !canSave.value)) return
    const { start, end } = state
    state.busy = write ? 'save' : 'read'
    state.error = state.message = ''
    try {
      if (write) {
        const approved = await confirm({
          title: '更新 LED 熄灯时段？',
          message: (device.alias || device.devId || '设备') + '（' + device.ip + '）将立即保存新设置：' + describe({ start, end }),
          confirmText: '确认保存'
        })
        if (!approved || closed) return
      }
      const { data } = write
        ? await api.post(url, { start, end, confirm: true, expected: { ...state.current } }, { timeout: 60000 })
        : await api.get(url)
      if (closed) return
      if (!instance || data?.instance_id !== instance) {
        state.error = '设备实例已变更或无法确认，请重新打开详情。'
        state.current = null
        return
      }
      if (data?.ok !== true || !valid(data) || (write && (data.start !== start || data.end !== end))) {
        state.error = '设备返回的时段无法确认，请重新读取。'
        state.current = null
        return
      }
      state.current = { start: data.start, end: data.end, instance_id: instance }
      state.start = data.start
      state.end = data.end
      state.message = write ? '已保存并回读确认' : '已读取'
    } catch (e) {
      state.current = null
      state.error = errText(e, write ? '保存结果未确认' : '读取失败，请检查设备连接和固件支持情况')
      if (write) state.error += '。请先重新读取设备时段。'
    } finally {
      state.busy = ''
    }
  }

  return { state, canSave, changed, request, close: () => { closed = true } }
}
