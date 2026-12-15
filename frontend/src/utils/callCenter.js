// Only finished calls can become dial drafts. Never guess or normalize masked numbers.
export function callbackNumber(record) {
  if (!['ended', 'failed'].includes(record?.state)) return ''
  const phone = typeof record.peer === 'string' ? record.peer.trim() : ''
  return /^\+?[0-9]{5,15}$/.test(phone) ? phone : ''
}

export const callFilters = [
  { label: '不限', direction: '', state: '' },
  { label: '来电', direction: 'incoming', state: '' },
  { label: '去电', direction: 'outgoing', state: '' },
  { label: '通话中', direction: '', state: 'answered' },
  { label: '失败', direction: '', state: 'failed' }
]

export function eventTab(value) {
  return value === 'calls' ? 'calls' : 'events'
}
