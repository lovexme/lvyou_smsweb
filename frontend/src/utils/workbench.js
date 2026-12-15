export const modules = { trend:'短信收发趋势', alerts:'需要关注', recent:'最近消息' }
export const shortcuts = {
  sms:['发短信','/dashboard?compose=sms'],
  calls:['通话中心','/events?tab=calls'],
  dial:['拨号','/dashboard?compose=dial'],
  ota:['OTA 升级','/dashboard?focus=ota'],
  devices:['设备管理','/dashboard'],
  numbers:['号码管理','/numbers'],
  inbox:['收件箱','/inbox'],
  alerts:['设备告警','/operations?tab=alerts'],
  tasks:['批量任务','/operations?tab=tasks'],
  timeline:['时间线','/operations?tab=timeline'],
  backups:['配置备份','/operations?tab=backups'],
  database:['整库备份','/operations?tab=database'],
  events:['事件中心','/events'],
  push:['推送接入','/push-setup']
}

// Only known identifiers are restored, never saved routes or message data.
function valid(keys, options) {
  return Array.isArray(keys)
    ? [...new Set(keys.filter(k => typeof k === 'string' && Object.hasOwn(options,k)))]
    : []
}

export function preferences(raw) {
  let parsed
  try { parsed=JSON.parse(raw) } catch { /* use defaults */ }
  const ordered=valid(parsed?.order,modules)
  const order=[...new Set([...ordered,...Object.keys(modules)])]
  const hidden=valid(parsed?.hidden,modules)
  const quick=valid(parsed?.quick,shortcuts).slice(0,4)
  return {
    order,
    hidden:hidden.length < order.length ? hidden : [],
    quick:quick.length ? quick : ['sms','dial','ota','devices'],
    hourly:parsed?.hourly === true
  }
}

export function trendRows(report, hourly) {
  const data=hourly ? report.hours : report.days
  return (data || []).map(d => {
    const ts=hourly ? d.hour : d.day
    const date=new Date((ts+28800)*1000).toISOString()
    return {
      ts, incoming:d.incoming, outgoing:d.outgoing,
      label:hourly ? date.slice(11,13)+'时' : date.slice(5,10).replace('-','/'),
      detail:date.slice(5,hourly ? 16 : 10).replace('T',' ')
    }
  })
}
