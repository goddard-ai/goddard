import type { SyntaxKind, SyntaxToken } from './diff-highlight'

type Scanner = (line: string | null, paint?: boolean) => SyntaxToken[]
type Fence = { marker: string; size: number; inner?: Scanner }

export function markdownScanner(embedded: (tag: string) => Scanner | undefined): Scanner {
  let fence: Fence | undefined
  return (line, paint = true) => {
    if (line === null) {
      fence = undefined
      return []
    }
    const match = /^( {0,3})(`{3,}|~{3,})/.exec(line)
    const run = match?.[2]
    const info = line.slice(match?.[0].length ?? 0)
    if (fence) {
      if (!run || run[0] !== fence.marker || run.length < fence.size || info.trim())
        return fence.inner?.(line, paint) ?? []
      fence = undefined
    } else if (run && !(run[0] === '`' && info.includes('`'))) {
      const tag = info.trim().split(/[,\s]/, 1)[0]!.toLowerCase()
      fence = { marker: run[0]!, size: Math.min(255, run.length), inner: embedded(tag) }
    } else {
      return paint ? prose(line) : []
    }
    if (!paint) return []
    const start = match![1]!.length
    const tokens: SyntaxToken[] = [{ start, end: start + run!.length, kind: 'meta' }]
    if (info.trim())
      tokens.push({
        start: line.length - info.trimStart().length,
        end: line.trimEnd().length,
        kind: 'ty',
      })
    return tokens
  }
}

function runEnd(line: string, start: number) {
  let end = start + 1
  while (line[end] === line[start]) end++
  return end
}

function prose(line: string) {
  const tokens: SyntaxToken[] = []
  function push(start: number, end: number, kind: SyntaxKind) {
    const last = tokens.at(-1)
    if (last?.kind === kind && last.end === start) last.end = end
    else if (tokens.length <= 256) tokens.push({ start, end, kind })
  }
  let i = 0
  const quote = /^ *(?:> *)+/.exec(line)?.[0]
  if (quote) {
    for (; i < quote.length; i++) if (line[i] === '>') push(i, i + 1, 'meta')
  }
  const marker = /^ *(?:[-*+]|\d{1,9}[.)])(?=[ \t]|$)/.exec(line.slice(i))?.[0]
  if (marker) {
    push(i, i + marker.length, 'meta')
    i += marker.length
    while (line[i] === ' ') i++
    if (/^\[[ xX]\](?=[ \t]|$)/.test(line.slice(i))) {
      push(i, i + 3, 'literal')
      i += 3
    }
  }
  const content = line.slice(i).trimStart()
  i = line.length - content.length
  if (/^#{1,6}(?:[ \t]|$)/.test(content)) {
    push(i, line.length, 'keyword')
    return tokens
  }
  if (/^([-*_=])\1{2,}\s*$/.test(content)) {
    push(i, line.length, 'meta')
    return tokens
  }

  // Failed openers often share a closer. Reuse each search until the cursor
  // passes it, including failed searches in runs of unmatched brackets.
  const closers = new Map<string, number>()
  function close(from: number, marker: string) {
    const cached = closers.get(marker)
    if (cached !== undefined && cached >= from) return cached
    let end = from
    while (end < line.length && line[end] !== marker) end += line[end] === '\\' ? 2 : 1
    closers.set(marker, end)
    return end
  }
  if (line[i] === '[') {
    const end = close(i + 1, ']')
    if (line[end + 1] === ':') {
      push(i, end + 1, 'function')
      push(end + 1, line.length, 'comment')
      return tokens
    }
  }
  const unmatched = new Set<string>()
  let angleEnd = -1
  let lastSpace = -1
  let lastAddress = -1
  while (i < line.length && tokens.length <= 256) {
    const char = line[i]!
    if (char === '\\') {
      i += 2
      continue
    }
    if (char === '`' || char === '*' || char === '_') {
      const start = i
      i = runEnd(line, i)
      const size = i - start
      const code = char === '`'
      if (
        !code &&
        (size > 3 ||
          i === line.length ||
          /\s/.test(line[i]!) ||
          (char === '_' && /[\p{L}\p{N}]$/u.test(line.slice(0, start))))
      )
        continue
      const marker = line.slice(start, i)
      if (unmatched.has(marker)) continue
      let at = line.indexOf(char, i)
      while (at !== -1) {
        const end = runEnd(line, at)
        if (
          code
            ? end - at === size
            : end - at >= size &&
              at > i &&
              !/\s/.test(line[at - 1]!) &&
              (char !== '_' || !/^[\p{L}\p{N}]/u.test(line.slice(at + size)))
        ) {
          i = at + size
          push(start, i, code ? 'string' : 'literal')
          break
        }
        at = line.indexOf(char, end)
      }
      if (at === -1) unmatched.add(marker)
      continue
    }
    if (char === '[' || (char === '!' && line[i + 1] === '[')) {
      const label = close(i + (char === '!' ? 2 : 1), ']')
      if (line[label + 1] === '(') {
        const dest = close(label + 2, ')')
        if (dest < line.length) {
          push(i, label + 1, 'function')
          push(label + 1, dest + 1, 'comment')
          i = dest + 1
          continue
        }
      }
    } else if (char === '<') {
      // All openers before the next '>' share its final whitespace and
      // address marker. Scan that range once even for malformed HTML.
      if (i >= angleEnd) {
        angleEnd = i + 1
        while (angleEnd < line.length && line[angleEnd] !== '>') {
          if (/\s/.test(line[angleEnd]!)) lastSpace = angleEnd
          if (line[angleEnd] === '@' || line.startsWith('://', angleEnd)) lastAddress = angleEnd
          angleEnd++
        }
      }
      if (angleEnd < line.length && lastSpace < i && lastAddress > i) {
        push(i, angleEnd + 1, 'function')
        i = angleEnd + 1
        continue
      }
    } else if (char === '|') push(i, i + 1, 'meta')
    i++
  }
  return tokens
}
