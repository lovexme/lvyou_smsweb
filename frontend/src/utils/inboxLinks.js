// 只传本地记录的数字主键，不把号码、正文或设备信息放入地址栏。
export const unreadPath = '/inbox?unread=1'

export function recentPath(id) {
  return Number.isSafeInteger(id) && id > 0 ? '/inbox?messageId=' + id : '/inbox'
}

export function inboxTarget(query) {
  const raw = query.messageId
  const messageId = typeof raw === 'string' && /^[1-9]\d*$/.test(raw) && Number.isSafeInteger(+raw)
    ? +raw : null
  return { messageId, unread: messageId === null && query.unread === '1' }
}
