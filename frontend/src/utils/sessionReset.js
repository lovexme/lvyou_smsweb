// v5.2.1 P1-14 会话失效统一清理注册表（纯逻辑，Node 可测）。
//
// 背景：各 composable 是模块级单例状态（配置明文弹窗、WiFi 密码、
// 短信表单、详情缓存等），Pinia store 之外 auth 清不到；视图本地
// 状态（收件箱/事件列表、设置页密码、增强转发弹窗）同理。
// 机制：状态持有方在模块加载/setup 时 registerSessionReset(fn)，
// auth 的 _becomeGuest（401/登出/改密失效同一入口）统一
// runSessionResets()。未加载的模块没有状态、也无需清理；视图
// unmount 时注销，避免闭包长期持有已卸载组件状态。
// 注册表本身不 import 任何业务模块，无循环依赖。

export function createSessionResetRegistry() {
  const fns = new Set()
  return {
    // 同一函数重复注册只登记一次；返回注销函数。
    register(fn) {
      if (typeof fn !== 'function') return () => {}
      fns.add(fn)
      return () => {
        fns.delete(fn)
      }
    },
    // 逐个执行，单个 reset 抛错不阻塞其余清理（明文清理优先于
    // 报错完整性）；返回 { ran, failed } 供调用方/测试核对。
    runAll() {
      let ran = 0
      let failed = 0
      for (const fn of [...fns]) {
        try {
          fn()
          ran++
        } catch {
          failed++
        }
      }
      return { ran, failed }
    },
    get size() {
      return fns.size
    },
    clear() {
      fns.clear()
    }
  }
}

const _registry = createSessionResetRegistry()

export function registerSessionReset(fn) {
  return _registry.register(fn)
}

export function runSessionResets() {
  return _registry.runAll()
}

export function sessionResetCount() {
  return _registry.size
}
