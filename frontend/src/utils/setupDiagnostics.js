// 诊断摘要只允许已知枚举、计数和版本号，避免把 IP、网卡名、回调内容或口令发到群里。
function modeName(mode) {
  return mode === 'host' ? 'Host' : mode === 'bridge' ? 'Bridge' : ''
}

function flag(value, yes, no) {
  return value === true ? yes : value === false ? no : '未知'
}

function formatUptime(seconds) {
  if (!Number.isFinite(seconds) || seconds < 0) return '未知'
  if (seconds < 60) return '不到 1 分钟'
  const hours = Math.floor(seconds / 3600)
  return (hours ? hours + ' 小时 ' : '') + Math.floor(seconds / 60) % 60 + ' 分钟'
}

export function healthDescription(response) {
  const { status, data } = response ?? {}
  if (data?.status === 'degraded' && data.db === 'error' && status === 503 && typeof data.version === 'string' && data.version) {
    return { version: 'v' + data.version, status: '服务可达（数据库读取异常）' }
  }
  if (!(status >= 200 && status < 300) || data?.status !== 'ok') return null
  return {
    version: data.version ? 'v' + data.version : '未知',
    status: data.db === 'ok' ? '在线（数据库可读）' : '在线'
  }
}

export function describeDeployment(deployment) {
  const { container, networkMode, network, port, uptime_seconds: uptime } = deployment
  const checks = deployment.checks ?? {}
  const declared = modeName(networkMode)
  const inferred = network?.mode === 'likely_host' ? 'Host' : network?.mode === 'likely_bridge' ? 'Bridge' : ''
  const mount = checks.mount === 'detected' ? '已检测到挂载'
    : checks.mount === 'unconfirmed' ? '挂载未确认'
      : checks.mount === 'not_applicable' && container === false ? '不适用' : '未知'
  return {
    environment: flag(container, 'Docker 容器', '本机进程'),
    port: Number.isInteger(port) && port > 0 && port <= 65535 ? port : '未知',
    declared: container === false ? '不适用' : declared || '未声明',
    inferred: container === false ? '不适用' : inferred ? '可能是 ' + inferred : '无法判断',
    mismatch: Boolean(container && inferred && declared && inferred !== declared),
    uptime: formatUptime(uptime),
    scan: typeof network?.automatic === 'string' && network.automatic ? network.automatic
      : network?.automatic === null ? '未选定' : '未知',
    ipv6: flag(checks.ipv6Listening, '已开启', '未开启'),
    directory: flag(checks.directoryWritable, '通过', '未通过'),
    db: flag(checks.dbWritable, '通过', '未通过'),
    mount,
    backup: flag(checks.upgradeBackup, '已检测到本次升级备份', '未检测到本次升级备份'),
    requireDb: flag(checks.requireExistingDb, '启动时必须有原数据库', '启动时允许创建新数据库')
  }
}

export function diagnosticSummary(deployment, version) {
  const info = describeDeployment(deployment)
  const release = typeof version === 'string' && /^v?\d+\.\d+\.\d+$/.test(version)
    ? ' v' + version.replace(/^v/, '') : ''
  const network = deployment.network
  const count = Array.isArray(network?.choices) ? network.choices.length : '未知'
  const scan = network?.automatic ? '已选定' : network?.automatic === null ? '未选定' : '未知'
  const scanLabel = Array.isArray(network?.choices) && network.choices.some(choice =>
    choice?.cidr === network.automatic && choice.source === 'BMSCANCIDR')
    ? '指定扫描范围' : '自动扫描范围'
  const mode = deployment.container === true ? '，网络声明 ' + info.declared + '，网卡推测 ' + info.inferred : ''
  return [
    '绿邮控制台' + release + ' · 部署诊断（已隐藏地址和网卡名）',
    info.environment + mode,
    '监听端口 ' + info.port + '，面板 IPv6 ' + info.ipv6,
    'IPv4 候选网段 ' + count + '，' + scanLabel + scan,
    '数据库写入检查 ' + info.db + '，目录文件探测 ' + info.directory + '，数据目录 ' + info.mount,
    '备份检查 ' + info.backup + '，数据库策略 ' + info.requireDb
  ].join('\n')
}
