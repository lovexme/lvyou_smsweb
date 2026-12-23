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

// The scheduler waits a full interval after an overrun instead of launching
// overlapping rounds. Warn about the measured cadence, not a guessed fleet size.
export function probeRoundRisk(policy) {
  const interval = Number(policy?.effective_interval_seconds)
  const window = Number(policy?.offline_window_seconds)
  const duration = Number(policy?.last_round?.duration_ms) / 1000
  if (!Number.isFinite(duration) || duration < 0 || interval <= 0 || window <= 0) return null
  const overrun = duration >= interval
  const mayAppearOffline = interval + duration >= window
  if (!overrun && !mayAppearOffline) return null
  return { interval, duration, window, overrun, mayAppearOffline }
}
