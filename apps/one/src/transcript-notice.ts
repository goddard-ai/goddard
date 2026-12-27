import type { Message } from '@waku/client'

export function noticeLayout(message: Pick<Message, 'role' | 'notice'>) {
  const status = message.notice?.type === 'status' ? message.notice.kind : undefined
  if (message.role === 'assistant' && status) return { centered: false, status }
  if (message.role === 'system' && message.notice?.type !== 'landed')
    return { centered: true, status }
  return null
}

// Notices are literal text. Only bare web URLs get link behavior, with
// surrounding punctuation and unmatched closing delimiters left in the prose.
export function noticeParts(source: string) {
  const parts: Array<{ text: string; link?: true }> = []
  let cursor = 0
  for (const match of source.matchAll(/(?<![\p{L}\p{M}\p{N}\p{Pc}])https?:\/\/[^\s<>"`\\]+/giu)) {
    const candidate = match[0]
    const pairs: Record<string, string> = { '(': ')', '[': ']', '{': '}' }
    const balance: Record<string, number> = { ')': 0, ']': 0, '}': 0 }
    for (const char of candidate) {
      if (pairs[char]) balance[pairs[char]!]!++
      else if (char in balance) balance[char]!--
    }
    let end = candidate.length
    while (end) {
      const last = candidate[end - 1]!
      if (last in balance && balance[last]! < 0) balance[last]!++
      else if (!".,:;?!'".includes(last)) break
      end--
    }
    if (match.index > cursor) parts.push({ text: source.slice(cursor, match.index) })
    parts.push({ text: candidate.slice(0, end), link: true })
    cursor = match.index + end
  }
  if (cursor < source.length) parts.push({ text: source.slice(cursor) })
  return parts
}
