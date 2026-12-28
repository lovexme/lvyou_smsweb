// 从短信正文提取验证码：
// 1) 先找「验证码/校验码/code/pin」等关键词紧邻的 4-8 位数字；
// 2) 没有关键词时，只在正文出现「验证/登录/注册/绑定/校验/安全」等语境词时，
//    才把独立 4-8 位数字当验证码（排除 19xx/20xx 年份），避免金额、年份误报。
const KEYWORD_RE = /(?:验证码|校验码|动态码|确认码|安全码|登录码|激活码|口令|code|otp|pin)\s*(?:is|[:：是为])?\s*(?<!\d)(\d{4,8})(?!\d)/i
const CONTEXT_RE = /验证|登录|绑定|认证|校验|安全|verify|login/i
const DIGITS_RE = /(?<!\d)(\d{4,8})(?!\d)/g

export function extractOtp(text) {
  const s = String(text ?? '')
  if (!s) return ''
  const kw = s.match(KEYWORD_RE)
  if (kw) return kw[1]
  if (!CONTEXT_RE.test(s)) return ''
  const candidates = [...s.matchAll(DIGITS_RE)].map(m => m[1])
    .filter(d => !(d.length === 4 && /^(19|20)\d{2}$/.test(d)))
  return candidates.length ? candidates[0] : ''
}
