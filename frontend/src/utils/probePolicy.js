export const PROBE_PRESET_MINUTES = [10, 15, 20, 30, 40]

export function asProbePolicy(mode, customMinutes, policy) {
  if (!policy) return null
  if (mode === 'deployment') return { mode: 'deployment' }
  if (mode === 'off') return { mode: 'custom', interval_seconds: 0 }
  const raw = mode === 'custom' ? customMinutes : mode
  if (typeof raw !== 'number' && (typeof raw !== 'string' || !/^\d+$/.test(raw))) return null
  const minutes = Number(raw)
  const seconds = minutes * 60
  return Number.isSafeInteger(seconds) && Number.isInteger(minutes) &&
    seconds >= policy.minimum_interval_seconds && seconds < policy.offline_window_seconds
    ? { mode: 'custom', interval_seconds: seconds } : null
}

export function probeChoice(policy) {
  const saved = policy.saved_interval_seconds
  if (saved == null) return { mode: 'deployment', customMinutes: '' }
  if (saved === 0) return { mode: 'off', customMinutes: '' }
  const minutes = saved / 60
  return policy.override_applied && PROBE_PRESET_MINUTES.includes(minutes)
    ? { mode: String(minutes), customMinutes: '' }
    : { mode: 'custom', customMinutes: minutes }
}

export function probeLoad(count, seconds) {
  if (!Number.isFinite(count) || count < 0 || !Number.isFinite(seconds) || seconds <= 0) return null
  return Math.ceil(count * 3600 / seconds)
}
