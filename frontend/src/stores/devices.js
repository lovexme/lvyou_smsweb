// 设备列表状态与动作（原版结构保留）。阶段3对齐修复：
// - refresh 请求序号防竞态：旧响应不得覆盖新搜索/分页结果；
// - 选择集上限 64 台提前拦截（阶段2批量上限统一 64）；
// - 写操作查 ok 字段、失败保留选择与输入，不假成功；
// - 批量删除逐台 results：只清已删台，失败台保留选择并报明细。
import { defineStore } from 'pinia'
import { computed, ref, watch } from 'vue'

import {
  BATCH_MAX,
  apiErrorText,
  batchDeleteDevices,
  deleteDeviceById,
  fetchDeviceGroups,
  fetchDevicesPage,
  fetchNumbersPage,
  setDeviceAlias,
  setDeviceGroup
} from '../api/endpoints'
import { normalizeBatchResults } from '../utils/responseContracts'
import { displayName } from '../utils/format'
import { clampPage, planToggleSelectAll } from '../utils/v511'
import { useNoticeStore } from './notice'

const DEFAULT_PAGE_SIZE = 100

export const useDevicesStore = defineStore('devices', () => {
  const devices = ref([])
  const numbers = ref([])
  // v5.1.1 发送卡选择器改为服务端搜索（keyword+分页），不再预取前
  // 1000 个号码维护 allNumbers。
  const groups = ref([])

  const devicesTotal = ref(0)
  const numbersTotal = ref(0)
  const devicesOnline = ref(0)
  const devicesOffline = ref(0)
  const devicesPage = ref(1)
  const devicesPageSize = ref(DEFAULT_PAGE_SIZE)
  const devicesPages = ref(0)
  const numbersPage = ref(1)
  const numbersPageSize = ref(DEFAULT_PAGE_SIZE)
  const numbersPages = ref(0)

  const searchText = ref('')
  const groupFilter = ref('all')
  const selectedIds = ref([])
  const selectedInstances = ref({})
  const selectedLabels = ref({})
  let displayedQuery = ''
  let displayedGroup = 'all'

  function selectionMatchesFilter() {
    if (displayedQuery === searchText.value.trim() && displayedGroup === groupFilter.value) return true
    useNoticeStore().set('筛选结果尚未更新，请刷新后再选择设备。', 'warn')
    return false
  }

  function keepVisibleSelection() {
    const visible = new Set(devices.value.map(d => d.id))
    replaceSelection(selectedIds.value.filter(id => visible.has(id)))
  }

  // 失败项重选：把勾选精确替换成给定 id（优先用它们原有的实例身份）。
  function selectOnly(ids) {
    const uniq = [...new Set((ids || []).filter(id => Number.isSafeInteger(id)))]
    const page = new Map(devices.value.map(d => [d.id, d.instance_id]))
    const usable = uniq.filter(id => selectedInstances.value[id] || page.get(id))
    replaceSelection(usable)
    return usable.length
  }

  // 设备选择器：按当前筛选条件跨页选中（上限 BATCH_MAX；超出取前 BATCH_MAX 台）。
  async function selectFiltered() {
    if (!selectionMatchesFilter()) return null
    const total = devicesTotal.value
    if (!total) return { selected: 0, total: 0, truncated: false }
    const page = await fetchDevicesPage({
      page: 1, pageSize: Math.min(BATCH_MAX, total),
      q: searchText.value.trim(), group: groupFilter.value
    })
    const items = page.items.slice(0, BATCH_MAX)
    const ids = items.map(d => d.id)
    selectedInstances.value = Object.fromEntries(items.map(d => [d.id, d.instance_id]))
    selectedLabels.value = Object.fromEntries(items.map(d => [d.id,
      [...new Set([displayName(d), d.ip, d.grp].filter(Boolean))].join(' · ')]))
    selectedIds.value = ids
    return { selected: ids.length, total, truncated: total > ids.length }
  }

  // 跨页保留勾选时的设备身份，后台刷新不能悄悄替换选中目标。
  function replaceSelection(ids) {
    const previous = selectedInstances.value
    const page = new Map(devices.value.map(d => [d.id, d.instance_id]))
    selectedInstances.value = Object.fromEntries(ids.map(id => [
      id, Object.hasOwn(previous, id) ? previous[id] : page.get(id)
    ]))
    selectedLabels.value = Object.fromEntries(ids.map(id => {
      const device = devices.value.find(d => d.id === id && d.instance_id === selectedInstances.value[id])
      const label = device ? [...new Set([displayName(device), device.ip, device.grp].filter(Boolean))].join(' · ') : ''
      return [id, label || selectedLabels.value[id] || '']
    }))
    selectedIds.value = ids
  }
  const loading = ref(false)
  const numbersStale = ref(false)
  const numbersUpdatedAt = ref(null)
  const devicesStale = ref(false)
  const devicesUpdatedAt = ref(null)

  const uniqueGroups = computed(() => {
    const seen = new Set(['all'])
    groups.value.forEach(g => { if (g) seen.add(g) })
    devices.value.forEach(d => { if (d.grp) seen.add(d.grp) })
    return Array.from(seen)
  })

  const onlineCount = computed(() => devicesOnline.value)
  const offlineCount = computed(() => devicesOffline.value)
  const selectedCount = computed(() => selectedIds.value.length)
  const _selectedSet = computed(() => new Set(selectedIds.value))

  // 服务端已过滤/分页，此处为恒等 getter（原版绑定兼容）。
  const filteredDevices = computed(() => devices.value)
  const filteredNumbers = computed(() => numbers.value)

  // 请求序号：只有最新一次 refresh 可以写状态/清 loading，
  // 快速搜索、翻页、手动刷新并发时旧响应直接丢弃。
  let _refreshSeq = 0

  // 分页夹紧（复核 10）：删除后总页数变少、当前页越界时，按新总数
  // 夹紧页码重取末页。如 101 台每页 100 在第 2 页删 1 台剩 100，
  // 重取第 1 页显示 100 台，而不是停在空的第 2 页显示 0 台。
  // 设备与号码列表各自独立夹紧。
  async function _fetchClamped(fetchFn, page, pageSize, extra, active = () => true) {
    let requested = page
    let result = await fetchFn({ page: requested, pageSize, ...extra })
    for (let attempt = 0; attempt < 3 && active(); attempt++) {
      const clamped = clampPage(requested, result.total, result.pageSize || pageSize)
      if (clamped === requested) break
      requested = clamped
      result = await fetchFn({ page: requested, pageSize, ...extra })
    }
    // 展示页码以最后实际请求的夹紧页为准，不被后端回显的越界页带偏。
    return { ...result, page: requested }
  }

  function _applyDevicePage(devPage) {
    // A row id may be recycled after rescanning. Do not present the new
    // instance as selected; IDs from other pages keep their old binding.
    const page = new Map(devPage.items.map(d => [d.id, d.instance_id]))
    const valid = selectedIds.value.filter(id =>
      !page.has(id) || (!!selectedInstances.value[id] && page.get(id) === selectedInstances.value[id]))
    if (valid.length !== selectedIds.value.length) {
      replaceSelection(valid)
      useNoticeStore().set('部分已选设备身份变化，已取消这些选择，请重新确认。', 'warn')
    }
    devices.value = devPage.items
    devicesTotal.value = devPage.total
    devicesOnline.value = devPage.onlineCount || 0
    devicesOffline.value =
      devPage.offlineCount ?? Math.max((devPage.total || 0) - (devPage.onlineCount || 0), 0)
    devicesPage.value = devPage.page
    devicesPageSize.value = devPage.pageSize
    devicesPages.value = devPage.pages
    devicesUpdatedAt.value = Date.now()
    devicesStale.value = false
  }

  async function _refreshDevicePage(seq, extra, visible = () => true, target = devicesPage.value) {
    const active = () => seq === _refreshSeq && visible()
    try {
      const page = await _fetchClamped(fetchDevicesPage, target, devicesPageSize.value, extra, active)
      if (!active()) return false
      _applyDevicePage(page)
      displayedQuery = extra.q
      displayedGroup = extra.group
      return true
    } catch (e) {
      if (!active()) return false
      devicesStale.value = true
      throw e
    }
  }

  async function _refreshNumberPage(seq, extra, visible = () => true, target = numbersPage.value) {
    const active = () => seq === _refreshSeq && visible()
    try {
      const page = await _fetchClamped(fetchNumbersPage, target, numbersPageSize.value, extra, active)
      if (!active()) return false
      numbers.value = page.items
      numbersTotal.value = page.total
      numbersPage.value = page.page
      numbersPageSize.value = page.pageSize
      numbersPages.value = page.pages
      numbersUpdatedAt.value = Date.now()
      numbersStale.value = false
      return true
    } catch (e) {
      if (!active()) return false
      numbersStale.value = true
      throw e
    }
  }

  const refreshDeviceStatus = visible => _refreshStatus(_refreshDevicePage, visible)
  const refreshNumberStatus = visible => _refreshStatus(_refreshNumberPage, visible)
  let _statusBusy = false
  async function _refreshStatus(fetchPage, visible = () => true) {
    if (loading.value || _statusBusy || _searchDebounce !== null || !visible()) return false
    _statusBusy = true
    const seq = ++_refreshSeq
    try {
      return await fetchPage(seq, { q: searchText.value.trim(), group: groupFilter.value }, visible)
    } catch {
      return false // stale banner communicates failure without repeating toasts
    } finally {
      _statusBusy = false
    }
  }

  // Keep the committed page and its list together until the request succeeds.
  async function refresh({ devicePage, numberPage } = {}) {
    const notice = useNoticeStore()
    const seq = ++_refreshSeq
    loading.value = true
    const extra = { q: searchText.value.trim(), group: groupFilter.value }
    try {
      // Device data becomes visible as soon as its own request finishes. An
      // unavailable or slow numbers endpoint must not hold that snapshot back.
      const [devResult, numResult] = await Promise.allSettled([
        _refreshDevicePage(seq, extra, undefined, devicePage),
        _refreshNumberPage(seq, extra, undefined, numberPage)
      ])
      if (seq !== _refreshSeq) return false
      const httpStatus = result => result.reason?.response?.status
      if ([devResult, numResult].some(result => httpStatus(result) === 401)) return false
      if (devResult.status === 'rejected') {
        notice.set(apiErrorText(devResult.reason, '设备状态获取失败，已保留上次结果'), 'err')
      } else if (numResult.status === 'rejected') {
        notice.set('号码列表获取失败，已保留上次结果', 'warn')
      }

      // 分组为辅助数据：失败保留旧值，不遮盖设备/号码错误。
      const [groupResult] = await Promise.allSettled([fetchDeviceGroups()])
      if (seq !== _refreshSeq) return false
      if (groupResult.status === 'fulfilled') {
        groups.value = groupResult.value
      } else if (devResult.status === 'fulfilled' && numResult.status === 'fulfilled' && httpStatus(groupResult) !== 401) {
        notice.set('分组列表获取失败，已保留上次结果', 'warn')
      }
      return devResult.status === 'fulfilled' && devResult.value
    } finally {
      if (seq === _refreshSeq) loading.value = false
    }
  }

  let _searchDebounce = null
  let resetting = false
  function clearFilteredSelection() {
    if (!selectedIds.value.length) return
    clearSelection()
    useNoticeStore().set('筛选条件已更改，已取消之前勾选的设备。', 'info')
  }
  watch(searchText, () => {
    if (resetting) return
    clearFilteredSelection()
    if (_searchDebounce) clearTimeout(_searchDebounce)
    _searchDebounce = setTimeout(() => {
      _searchDebounce = null
      refresh({ devicePage: 1, numberPage: 1 })
    }, 250)
  }, { flush: 'sync' })
  watch(groupFilter, () => {
    if (resetting) return
    clearFilteredSelection()
    clearTimeout(_searchDebounce)
    _searchDebounce = null
    refresh({ devicePage: 1, numberPage: 1 })
  }, { flush: 'sync' })

  function setDevicesPage(n) {
    const target = Math.max(1, Math.min(devicesPages.value || 1, Number(n) || 1))
    if (target === devicesPage.value) return
    return refresh({ devicePage: target })
  }

  function setNumbersPage(n) {
    const target = Math.max(1, Math.min(numbersPages.value || 1, Number(n) || 1))
    if (target === numbersPage.value) return
    return refresh({ numberPage: target })
  }

  // 返回是否成功选中；达上限明确拦截并提示，不静默超限等后端 400。
  function toggleSelect(id) {
    const notice = useNoticeStore()
    const idx = selectedIds.value.indexOf(id)
    if (idx > -1) {
      replaceSelection(selectedIds.value.filter(item => item !== id))
      return true
    }
    if (!selectionMatchesFilter()) return false
    if (selectedIds.value.length >= BATCH_MAX) {
      notice.set(`单次批量操作最多 ${BATCH_MAX} 台，已达上限，请先取消部分选择`, 'warn')
      return false
    }
    replaceSelection([...selectedIds.value, id])
    return true
  }

  // 全选与批量上限 64 共存（复核界面容量）：每页 100 台时首点选满
  // 64 台，再点取消本页已选的 64 台（旧逻辑因本页未全选而永远加选、
  // 无法取消）。规则见 utils/v511.js planToggleSelectAll，有测试覆盖。
  function toggleSelectAll() {
    if (!selectionMatchesFilter()) return false
    const notice = useNoticeStore()
    const plan = planToggleSelectAll(
      selectedIds.value,
      devices.value.map(d => d.id),
      BATCH_MAX
    )
    replaceSelection(plan.selectedIds)
    if (plan.action === 'deselect-visible' && plan.removed > 0) {
      notice.set(`已取消本页已选 ${plan.removed} 台`, 'info')
    } else if (plan.action === 'blocked') {
      notice.set(
        `单次批量操作最多 ${BATCH_MAX} 台且已达上限，本页无已选可取消，请先取消其他页选择`,
        'warn'
      )
    } else if (plan.skipped > 0) {
      notice.set(
        `单次批量操作最多 ${BATCH_MAX} 台，已选中 ${plan.selectedIds.length} 台，另有 ${plan.skipped} 台未选中；再次点击全选可取消本页已选`,
        'warn'
      )
    }
  }

  function isSelected(id) {
    return _selectedSet.value.has(id)
  }

  function clearSelection() {
    replaceSelection([])
  }

  function _assertOk(response, fallback) {
    const data = (response && response.data) || {}
    if (data.ok !== true) {
      throw new Error(data.detail || data.error || fallback)
    }
    return data
  }

  async function rename(device, alias) {
    const notice = useNoticeStore()
    const session = deleteSession
    const expected = device.instance_id
    if (!expected?.trim()) {
      notice.set('缺少设备身份，请刷新列表后重试。', 'warn')
      return false
    }
    try {
      const response = await setDeviceAlias(device.id, alias, expected)
      if (session !== deleteSession) return false
      _assertOk(response, '更新别名失败')
      notice.set('已更新别名', 'ok')
      await refresh()
      return true
    } catch (e) {
      if (session === deleteSession) notice.set(apiErrorText(e, '更新别名失败'), 'err')
      return false
    }
  }

  async function regroup(device, group) {
    const notice = useNoticeStore()
    const session = deleteSession
    const expected = device.instance_id
    if (!expected?.trim()) {
      notice.set('缺少设备身份，请刷新列表后重试。', 'warn')
      return false
    }
    try {
      const response = await setDeviceGroup(device.id, group, expected)
      if (session !== deleteSession) return false
      _assertOk(response, '更新分组失败')
      notice.set('已更新分组', 'ok')
      await refresh()
      return true
    } catch (e) {
      if (session === deleteSession) notice.set(apiErrorText(e, '更新分组失败'), 'err')
      return false
    }
  }

  // 只清理确认过且明确删除成功的实例。登出后旧响应不得清空新会话的选择。
  let deleteSession = 0
  let deleteBusy = false
  async function deleteOne(id, expected) {
    const notice = useNoticeStore()
    if (deleteBusy || !expected?.trim()) return false
    const session = deleteSession
    deleteBusy = true
    try {
      const response = await deleteDeviceById(id, expected)
      if (session !== deleteSession) return false
      const data = _assertOk(response, '删除失败')
      if (data.ok !== true || data.id !== id || data.deleted !== 1) {
        notice.set('未收到删除结果，请刷新列表核对。', 'warn')
        return false
      }
      if (selectedInstances.value[id] === expected) {
        replaceSelection(selectedIds.value.filter(item => item !== id))
      }
      notice.set('已删除', 'ok')
      await refresh()
      return true
    } catch (e) {
      if (session === deleteSession) notice.set(apiErrorText(e, '删除失败'), 'err')
      return false
    } finally {
      if (session === deleteSession) deleteBusy = false
    }
  }

  async function batchDeleteSelected(ids, expected) {
    const notice = useNoticeStore()
    if (deleteBusy || !ids?.length || ids.length > BATCH_MAX || ids.some(id => !expected?.[id]?.trim())) return null
    const session = deleteSession
    deleteBusy = true
    try {
      const response = await batchDeleteDevices(ids, expected)
      if (session !== deleteSession) return null
      const results = normalizeBatchResults(ids, response?.data, 'delete')
      const deletedIds = new Set(results.filter(r => r.ok).map(r => r.id))
      const failed = results.filter(r => !r.ok)
      replaceSelection(selectedIds.value.filter(id => !deletedIds.has(id) || selectedInstances.value[id] !== expected[id]))
      const summary = `已删除 ${deletedIds.size}/${ids.length} 台`
      if (failed.length) {
        const detail = failed
          .map(r => `#${r.id}${r.ip ? ' ' + r.ip : ''} ${r.error || '删除失败'}`)
          .join('；')
        notice.set(`${summary}，失败或未确认 ${failed.length} 台：${detail}`, 'warn')
      } else {
        notice.set(summary, 'ok')
      }
      await refresh()
      return results
    } catch (e) {
      if (session === deleteSession) notice.set(apiErrorText(e, '删除失败'), 'err')
      return null
    } finally {
      if (session === deleteSession) deleteBusy = false
    }
  }

  // 会话失效/登出时清全部登录后数据（含 online/groups，修陈旧残留）。
  function reset() {
    deleteSession++
    deleteBusy = false
    _refreshSeq++
    if (_searchDebounce !== null) clearTimeout(_searchDebounce)
    _searchDebounce = null
    numbersStale.value = false; numbersUpdatedAt.value = null
    devicesStale.value = false; devicesUpdatedAt.value = null
    devices.value = []; numbers.value = []; groups.value = []
    devicesTotal.value = 0; numbersTotal.value = 0
    devicesOnline.value = 0; devicesOffline.value = 0
    devicesPage.value = 1; numbersPage.value = 1
    devicesPages.value = 0; numbersPages.value = 0
    // Clearing session filters must not start a new request after logout.
    resetting = true
    searchText.value = ''; groupFilter.value = 'all'
    resetting = false
    displayedQuery = ''
    displayedGroup = 'all'
    replaceSelection([]); loading.value = false
  }

  return {
    reset,
    devices,
    numbers,
    devicesTotal,
    numbersTotal,
    devicesPage,
    devicesPageSize,
    devicesPages,
    numbersPage,
    numbersPageSize,
    numbersPages,
    searchText,
    groupFilter,
    selectedIds,
    selectedInstances,
    selectedLabels,
    keepVisibleSelection,
    selectOnly,
    selectFiltered,
    loading,
    uniqueGroups,
    onlineCount,
    offlineCount,
    selectedCount,
    filteredDevices,
    filteredNumbers,
    devicesStale,
    devicesUpdatedAt,
    numbersStale,
    numbersUpdatedAt,
    refreshNumberStatus,
    refreshDeviceStatus,
    refresh,
    setDevicesPage,
    setNumbersPage,
    toggleSelect,
    toggleSelectAll,
    isSelected,
    clearSelection,
    rename,
    regroup,
    deleteOne,
    batchDeleteSelected,
    displayName
  }
})
