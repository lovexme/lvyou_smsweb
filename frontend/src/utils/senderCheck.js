// 按选择时的号码精确核对，搜索命中可能包括别名或其他设备。
export async function verifySender(sender, fetchPage, current) {
  for (let page = 1; current(); page++) {
    const data = await fetchPage({ page, pageSize: 100, keyword: sender.number })
    if (!current()) return false
    const match = data.items.find(n => n.deviceId === sender.deviceId && n.slot === sender.slot)
    if (match) return match.available === true && String(match.number).trim() === sender.number &&
      match.instance_id === sender.instanceId
    if (!Number.isInteger(data.pages) || page >= data.pages || !data.items.length) return false
  }
  return false
}
