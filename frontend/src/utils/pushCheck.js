// 推送接入自检（5.9.10）：只读判定，基于 /api/push/status 字段，不改任何配置。
export function pushDiagnostics(status, nowSec = Math.floor(Date.now() / 1000)) {
  const s = status && typeof status === 'object' ? status : {}
  const checks = []
  const add = (key, label, level, detail) => checks.push({ key, label, level, detail })

  const secret = s.secret_configured === true
  add('secret', '服务端密钥', secret ? 'ok' : 'fail',
    secret ? 'BMPUSHSECRET 已配置（不显示明文）' : '未配置 BMPUSHSECRET，设备上报会被拒绝')

  const enabled = s.enabled === true
  add('enabled', '接收端启用', enabled ? 'ok' : 'fail',
    enabled ? '推送接收已启用' : '推送接收未启用，确认启用配置并重启服务')

  const endpoint = String(s.endpoint || '')
  add('endpoint', '上报端点', endpoint ? 'ok' : 'warn',
    endpoint || '服务端未返回 endpoint')

  const template = String(s.path_endpoint_template || '')
  add('template', '路径密钥模板', template ? 'ok' : 'warn',
    template || '服务端未返回路径模板，只能用请求头密钥方式')

  const last = Number(s.last_received_ts)
  const hasLast = Number.isFinite(last) && last > 0
  const recent = hasLast && nowSec - last <= 86400
  add('recent', '最近接收', recent ? 'ok' : 'warn',
    !hasLast ? '尚未收到任何上报，按向导配置设备后等待'
      : recent ? '24 小时内收到过设备上报'
        : '超过 24 小时没有新上报，检查设备侧地址与消息开关')

  const events = Number(s.event_count)
  const hasEvents = Number.isFinite(events) && events > 0
  add('events', '事件记录', hasEvents ? 'ok' : 'warn',
    hasEvents ? `已接收 ${Math.floor(events)} 条事件` : '暂无事件记录')

  const unread = Number(s.inbox_unread)
  const hasUnread = Number.isFinite(unread) && unread > 0
  add('inbox', '收件箱未读', hasUnread ? 'ok' : 'warn',
    hasUnread ? `收件箱有 ${Math.floor(unread)} 条未读` : '收件箱暂无未读（可能已全部已读，或尚未收到上报）')

  return {
    ok: checks.every(c => c.level !== 'fail'),
    passed: checks.filter(c => c.level === 'ok').length,
    total: checks.length,
    checks
  }
}
