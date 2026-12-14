import { useNoticeStore } from '../stores'
import { errText } from '../api/client'

// notice store 的薄适配 + 统一错误文案（errText 实现在 api/client，
// 处理 detail 字符串/422 数组/网络错误，见该文件）。
export function useNotice() {
  const noticeStore = useNoticeStore()
  const setNotice = (text, type = 'info') => noticeStore.set(text, type)
  const clearNotice = () => noticeStore.clear()
  return { setNotice, clearNotice, errText }
}

export { errText }
