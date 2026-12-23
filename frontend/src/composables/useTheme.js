import { ref, onMounted } from 'vue'

const STORAGE_KEY = 'theme-preference'
const DARK_CLASS = 'dark-theme'

const isDark = ref(true)
let loaded = false

function _storageGet() {
  try {
    return localStorage.getItem(STORAGE_KEY)
  } catch {
    return null
  }
}

function _storageSet(value) {
  try {
    localStorage.setItem(STORAGE_KEY, value)
  } catch {
    // storage 不可用（私密模式）时只切当前会话主题
  }
}

function applyTheme(dark) {
  if (dark) {
    document.documentElement.classList.add(DARK_CLASS)
    document.documentElement.classList.remove('light-theme')
  } else {
    document.documentElement.classList.remove(DARK_CLASS)
    document.documentElement.classList.add('light-theme')
  }
  _storageSet(dark ? 'dark' : 'light')
}

// main.js 在 mount 前调用，避免浅色刷新先闪深色（原版无首帧处理）。
export function loadTheme() {
  if (loaded) return // route remounts must preserve the current in-memory selection
  loaded = true
  const saved = _storageGet()
  if (saved === 'dark' || saved === 'light') {
    isDark.value = saved === 'dark'
  } else {
    isDark.value = window.matchMedia('(prefers-color-scheme: dark)').matches
  }
  applyTheme(isDark.value)
}

export function toggleTheme() {
  loadTheme()
  isDark.value = !isDark.value
  applyTheme(isDark.value)
}

export function useTheme() {
  onMounted(() => {
    loadTheme()
  })

  return { isDark, toggleTheme, loadTheme }
}
