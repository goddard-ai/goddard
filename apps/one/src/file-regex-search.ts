import { RE2JS } from 're2js'
import { maxEditableFileUnits } from './file-size-limit'
import type { FileMatch } from './file-search'

export type RegexRequest = {
  text: string
  query: string
  matchCase: boolean
  wholeWord: boolean
}
export type RegexReplaceRequest = RegexRequest & {
  replacement: string
  only?: FileMatch
}

const word = /[\p{Alphabetic}\p{M}\p{Nd}\p{Pc}\u200c\u200d]/u
function wholeWord(text: string, start: number, end: number) {
  let before = start - 1
  if (
    before > 0 &&
    text.charCodeAt(before) >= 0xdc00 &&
    text.charCodeAt(before) <= 0xdfff
  )
    before--
  let last = end - 1
  if (
    last > start &&
    text.charCodeAt(last) >= 0xdc00 &&
    text.charCodeAt(last) <= 0xdfff
  )
    last--
  const left =
    start > 0 && word.test(String.fromCodePoint(text.codePointAt(before)!))
  const first = word.test(String.fromCodePoint(text.codePointAt(start)!))
  const right =
    end < text.length && word.test(String.fromCodePoint(text.codePointAt(end)!))
  const final = word.test(String.fromCodePoint(text.codePointAt(last)!))
  return left !== first && final !== right
}

// RE2 uses ASCII shorthand classes; desktop Rust regex uses Unicode by default.
function unicodeShorthands(pattern: string) {
  const wordClass = '\\p{Alphabetic}\\p{M}\\p{Nd}\\p{Pc}\\x{200C}\\x{200D}'
  let result = ''
  let inClass = false
  for (let i = 0; i < pattern.length; i++) {
    const char = pattern[i]!
    if (char === '[') {
      inClass = true
      result += char
      continue
    }
    if (char === ']') {
      inClass = false
      result += char
      continue
    }
    if (char !== '\\' || i + 1 === pattern.length) {
      result += char
      continue
    }
    const escaped = pattern[++i]!
    if (escaped === 'b' || escaped === 'B')
      throw new Error(
        'Unicode word-boundary escapes are not available; use Whole Word for complete matches.',
      )
    if (escaped === 'w') {
      result += inClass ? wordClass : `[${wordClass}]`
      continue
    }
    if (escaped === 'W') {
      if (inClass)
        throw new Error(
          'Negated Unicode word classes inside a character class are not available.',
        )
      result += `[^${wordClass}]`
      continue
    }
    const classes: Record<string, string> = {
      d: '\\p{Nd}',
      D: '\\P{Nd}',
      s: '\\p{White_Space}',
      S: '\\P{White_Space}',
    }
    result += classes[escaped] ?? `\\${escaped}`
  }
  return result
}

function expression(input: RegexRequest) {
  if (input.query.length > 1024)
    throw new Error('Regular expression is too long.')
  if (input.query.includes('(?-u'))
    throw new Error('Disabling Unicode mode is not available.')
  const flags = RE2JS.MULTILINE | (input.matchCase ? 0 : RE2JS.CASE_INSENSITIVE)
  let regex: RE2JS
  try {
    regex = RE2JS.compile(unicodeShorthands(input.query), flags)
  } catch (cause) {
    if (
      cause instanceof Error &&
      (cause.message.includes('not available') ||
        cause.message.includes('not supported'))
    )
      throw cause
    throw new Error('Invalid regular expression.')
  }
  if (regex.programSize() > 10_000)
    throw new Error('Regular expression is too complex.')
  return regex
}

function* matches(input: RegexRequest): Generator<RegExpMatchArray> {
  if (!input.query) return
  for (const match of expression(input).matchAll(input.text)) {
    const start = match.index!
    const end = start + match[0].length
    if (
      end === start ||
      (input.wholeWord && !wholeWord(input.text, start, end))
    )
      continue
    yield match
  }
}

/** Rust regex replacement uses $name, ${name}, $1, and $$ references. */
function expand(template: string, match: RegExpMatchArray) {
  let result = ''
  for (let index = 0; index < template.length;) {
    if (template[index] !== '$') {
      result += template[index++]
      continue
    }
    if (template[index + 1] === '$') {
      result += '$'
      index += 2
      continue
    }
    const rest = template.slice(index + 1)
    const named = /^(?:\{([A-Za-z0-9_]+)\}|([A-Za-z0-9_]+))/.exec(rest)
    if (!named) {
      result += '$'
      index++
      continue
    }
    const key = named[1] ?? named[2]!
    result += /^\d+$/.test(key)
      ? (match[Number(key)] ?? '')
      : (match.groups?.[key] ?? '')
    index += 1 + named[0].length
  }
  return result
}

export function findFileRegex(input: RegexRequest) {
  const result: FileMatch[] = []
  for (const match of matches(input)) {
    if (result.length === 20_000) return { matches: result, limited: true }
    result.push({ start: match.index!, end: match.index! + match[0].length })
  }
  return { matches: result, limited: false }
}

export function replaceFileRegex(input: RegexReplaceRequest) {
  const parts: string[] = []
  let batch: string[] = []
  let offset = 0
  let length = 0
  let count = 0
  for (const match of matches(input)) {
    const start = match.index!
    const end = start + match[0].length
    if (input.only && (start !== input.only.start || end !== input.only.end))
      continue
    const prefix = input.text.slice(offset, start)
    const replacement = expand(input.replacement, match)
    length += prefix.length + replacement.length
    if (length > maxEditableFileUnits)
      throw new Error('The replacement would make the file too large.')
    batch.push(prefix, replacement)
    offset = end
    count++
    if (count % 2048 === 0) {
      parts.push(batch.join(''))
      batch = []
    }
    if (input.only) break
  }
  const tail = input.text.slice(offset)
  if (length + tail.length > maxEditableFileUnits)
    throw new Error('The replacement would make the file too large.')
  parts.push(batch.join(''), tail)
  return { text: parts.join(''), count }
}
