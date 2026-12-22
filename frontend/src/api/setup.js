import { api, ensureOk } from './client'
import { setupPayload } from '../utils/setup'

export async function getSetupStatus() {
  const { data } = await api.get('/api/setup/status', { timeout: 6000 })
  if (data?.ok !== true || typeof data.required !== 'boolean') throw new Error('无法确认初始化状态')
  return data
}

export async function inspectSetup(code) {
  const { data } = await api.post('/api/setup/inspect', setupPayload(code), { timeout: 15000 })
  ensureOk(data, '身份验证失败')
  if (data?.ok !== true || !data.username || data.deployment?.ok !== true) {
    throw new Error('未能读取部署信息')
  }
  return data
}

export async function completeSetup(code, password) {
  const { data } = await api.post('/api/setup/complete', setupPayload(code, password))
  if (data?.ok !== true) throw new Error('无法确认设置结果')
  return data
}
