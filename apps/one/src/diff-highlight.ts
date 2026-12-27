import { markdownScanner } from './diff-markdown'
import { defaults, languages } from './diff-languages'
import type { DiffLine } from './diff-presentation'

export type SyntaxKind =
  | 'keyword'
  | 'literal'
  | 'ty'
  | 'function'
  | 'meta'
  | 'string'
  | 'comment'
  | 'number'
  | 'added'
  | 'removed'
// Offsets are JS string indices, so slicing never needs to round-trip through UTF-8.
export type SyntaxToken = { start: number; end: number; kind: SyntaxKind }
type Spec = Omit<typeof defaults, 'blockComment'> & { blockComment: string[] | null }
type Carry = { close: string; kind: 'comment' | 'string' }

const specs = new Map<string, Spec>()
for (const entry of languages) {
  const spec = { ...defaults, ...entry }
  for (const tag of entry.tags.split(' ')) specs.set(tag, spec)
}

function languageTag(path: string) {
  const name = path.slice(path.lastIndexOf('/') + 1).toLowerCase()
  if (name === 'makefile' || name === 'dockerfile') return name
  if (name === 'cargo.lock') return 'toml'
  if (name === 'composer.lock') return 'json'
  const dot = name.lastIndexOf('.')
  return dot > 0 ? name.slice(dot + 1) : ''
}

function closeAt(text: string, start: number, { close, kind }: Carry) {
  if (kind === 'comment') {
    const found = text.indexOf(close, start)
    return found < 0 ? -1 : found + close.length
  }
  for (let i = start; i < text.length; i++) {
    if (text[i] === '\\') i++
    else if (text.startsWith(close, i)) return i + close.length
  }
  return -1
}

function scanner(tag: string) {
  if (['md', 'markdown', 'mdx', 'mdown'].includes(tag)) return markdownScanner(codeScanner)
  return codeScanner(tag)
}

// Markdown fences may embed a code language, but never another Markdown scanner.
function codeScanner(tag: string) {
  if (tag === 'diff' || tag === 'patch')
    return (text: string | null): SyntaxToken[] => {
      if (!text) return []
      const kind =
        text.startsWith('+') && !text.startsWith('+++')
          ? 'added'
          : text.startsWith('-') && !text.startsWith('---')
            ? 'removed'
            : text.startsWith('@')
              ? 'meta'
              : /^[+di-]/.test(text)
                ? 'comment'
                : null
      return kind ? [{ start: 0, end: text.length, kind }] : []
    }
  const spec = specs.get(tag)
  if (!spec) return
  const words = new Map<string, SyntaxKind>()
  for (const [kind, list] of [
    ['ty', spec.types],
    ['literal', spec.literals],
    ['keyword', spec.keywords],
  ] as const) {
    for (const word of list.split(' ')) words.set(word, kind)
  }
  const extra = spec.extraIdentifier.replaceAll('-', '\\-')
  const identifier = new RegExp(
    '[\\p{Alphabetic}' + extra + '][\\p{Alphabetic}\\p{N}' + extra + ']*',
    'uy',
  )
  const number =
    /0[xXbBoO][a-zA-Z0-9_]*|[0-9](?:[eE][+-]|[a-zA-Z0-9_])*(?:\.[0-9](?:[eE][+-]|[a-zA-Z0-9_])*)?/y
  const call = /\s*\(/y
  let carry: Carry | undefined
  return (text: string | null, paint = true) => {
    if (text === null) {
      carry = undefined
      return []
    }
    const tokens: SyntaxToken[] = []
    let i = 0
    function push(end: number, kind?: SyntaxKind) {
      if (paint && kind && end > i && tokens.length <= 256) tokens.push({ start: i, end, kind })
      i = end
    }
    if (carry) {
      const end = closeAt(text, 0, carry)
      push(end < 0 ? text.length : end, carry.kind)
      if (end < 0) return tokens
      carry = undefined
    } else if (
      spec.metaSigils.includes('#') &&
      !spec.lineComments.includes('#') &&
      /^\s*#/.test(text)
    ) {
      push(text.length, 'meta')
      return tokens
    }
    while (i < text.length) {
      const block = spec.blockComment
      const comment = block && text.startsWith(block[0]!, i)
      if (!comment && spec.lineComments.some((marker) => text.startsWith(marker, i))) {
        push(text.length, 'comment')
        break
      }
      const quote = spec.strings.find((marker) => text.startsWith(marker, i))
      if (comment || quote) {
        const delimiter: Carry = comment
          ? { close: block[1]!, kind: 'comment' }
          : { close: quote!, kind: 'string' }
        const end = closeAt(text, i + (comment ? block[0]! : quote!).length, delimiter)
        if (end < 0 && (comment || quote!.length > 1 || quote === '`')) carry = delimiter
        push(end < 0 ? text.length : end, delimiter.kind)
        continue
      }
      number.lastIndex = i
      if (number.test(text)) {
        push(number.lastIndex, 'number')
        continue
      }
      if (spec.metaSigils.includes(text[i]!)) {
        identifier.lastIndex = i + 1
        if (identifier.test(text)) {
          push(identifier.lastIndex, 'meta')
          continue
        }
      }
      identifier.lastIndex = i
      const word = identifier.exec(text)?.[0]
      if (!word) {
        i += text.codePointAt(i)! > 0xffff ? 2 : 1
        continue
      }
      call.lastIndex = identifier.lastIndex
      push(
        identifier.lastIndex,
        words.get(word) ??
          (spec.callFunctions && call.test(text)
            ? 'function'
            : spec.capitalizedTypes && /^\p{Uppercase}/u.test(word)
              ? 'ty'
              : undefined),
      )
    }
    return tokens
  }
}

// Context is painted from the new side, but must advance both scanners.
// Skip pathological lines rather than allocating an unbounded number of spans.
export function diffHighlighter(path?: string | null, language?: string) {
  const tag = language ?? (path && languageTag(path))
  if (!tag) return
  const before = scanner(tag)
  if (!before) return
  const after = scanner(tag)!
  return (line: DiffLine | null, paint = true) => {
    if (!line || line.kind === 'hunk' || line.kind === 'gap' || line.text.length > 16384) {
      before(null)
      after(null)
      return
    }
    const oldTokens =
      line.kind !== 'add' ? before(line.text, paint && line.kind === 'remove') : undefined
    const tokens = line.kind === 'remove' ? oldTokens : after(line.text, paint)
    if (paint && tokens?.length && tokens.length <= 256) line.tokens = tokens
  }
}
