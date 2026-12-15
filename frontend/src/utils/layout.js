export const modes = { classic: '经典', modern: '现代' }
export const densities = { compact: '紧凑', standard: '标准', detailed: '详细' }

export function parseLayout(raw) {
  let value
  try { value = JSON.parse(raw) } catch { value = null }
  return {
    mode: typeof value?.mode === 'string' && Object.hasOwn(modes, value.mode) ? value.mode : 'classic',
    density: typeof value?.density === 'string' && Object.hasOwn(densities, value.density) ? value.density : 'standard',
    collapsed: value?.collapsed === true
  }
}
