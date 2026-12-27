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

// RE2 uses ASCII shorthands and capture names. Keep Rust names in the
// replacement namespace and give the engine a unique ASCII name per group.
function translatePattern(pattern: string, names: Map<string, string>) {
  const wordClass = '\\p{Alphabetic}\\p{M}\\p{Nd}\\p{Pc}\\x{200C}\\x{200D}'
  let result = ''
  let inClass = false
  for (let i = 0; i < pattern.length; i++) {
    const char = pattern[i]!
    if (
      !inClass &&
      char === '(' &&
      (pattern.startsWith('(?<', i) || pattern.startsWith('(?P<', i))
    ) {
      const start = i + (pattern[i + 2] === 'P' ? 4 : 3)
      const end = pattern.indexOf('>', start)
      const name = pattern.slice(start, end)
      if (
        end < 0 ||
        names.has(name) ||
        !/^[\p{Alphabetic}_][\p{Alphabetic}\p{N}_.\[\]]*$/u.test(name)
      )
        throw new Error('Invalid capture name.')
      const alias = 'g' + names.size
      names.set(name, alias)
      result += '(?P<' + alias + '>'
      i = end
      continue
    }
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
  const names = new Map<string, string>()
  if (input.query.length > 1024)
    throw new Error('Regular expression is too long.')
  if (input.query.includes('(?-u'))
    throw new Error('Disabling Unicode mode is not available.')
  const flags = RE2JS.MULTILINE | (input.matchCase ? 0 : RE2JS.CASE_INSENSITIVE)
  let regex: RE2JS
  try {
    const pattern = translatePattern(input.query, names)
    // The workspace RE2JS patch gives these assertions Rust's Unicode rules.
    // They must participate in alternation and backtracking before a match wins.
    regex = RE2JS.compile(
      input.wholeWord ? `\\b(?:${pattern})\\b` : pattern,
      flags,
    )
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
  return { regex, names }
}

function* matches(input: RegexRequest, regex: RE2JS) {
  for (const match of regex.matchAll(input.text)) {
    if (match[0].length) yield match
  }
}

/** Rust regex replacement uses $name, ${name}, $1, and $$ references. */
function replacementParts(
  template: string,
  names: Map<string, string>,
  regex: RE2JS,
) {
  const groups = regex.namedGroups()
  const parts: (number | string)[] = []
  const lastBrace = template.lastIndexOf('}')
  let offset = 0
  for (
    let i = template.indexOf('$');
    i >= 0;
    i = template.indexOf('$', offset)
  ) {
    if (i > offset) parts.push(template.slice(offset, i))
    offset = i + 1
    if (template[offset] === '$') {
      parts.push('$')
      offset++
      continue
    }
    let key: string
    if (template[offset] === '{' && offset < lastBrace) {
      const end = template.indexOf('}', offset)
      key = template.slice(offset + 1, end)
      offset = end + 1
    } else {
      const name = /^[A-Za-z0-9_]+/.exec(template.slice(offset))
      if (!name) {
        parts.push('$')
        continue
      }
      key = name[0]
      offset += key.length
    }
    const alias = names.get(key)
    if (alias) parts.push(groups[alias]!)
    else if (/^\+?\d+$/.test(key)) parts.push(Number(key))
  }
  if (offset < template.length) parts.push(template.slice(offset))
  return parts
}

export function findFileRegex(input: RegexRequest) {
  const result: FileMatch[] = []
  if (!input.query) return { matches: result, limited: false }
  for (const match of matches(input, expression(input).regex)) {
    if (result.length === 20_000) return { matches: result, limited: true }
    result.push({ start: match.index!, end: match.index! + match[0].length })
  }
  return { matches: result, limited: false }
}

export function replaceFileRegex(input: RegexReplaceRequest) {
  if (!input.query) return { text: input.text, count: 0 }
  const { regex, names } = expression(input)
  const template = replacementParts(input.replacement, names, regex)
  const parts: string[] = []
  let batch: string[] = []
  let offset = 0
  let length = 0
  let count = 0
  for (const match of matches(input, regex)) {
    const start = match.index!
    const end = start + match[0].length
    if (input.only && (start !== input.only.start || end !== input.only.end))
      continue
    const prefix = input.text.slice(offset, start)
    batch.push(prefix)
    length += prefix.length
    for (const part of template) {
      const value = typeof part === 'number' ? match[part] : part
      if (!value) continue
      length += value.length
      if (length > maxEditableFileUnits)
        throw new Error('The replacement would make the file too large.')
      batch.push(value)
    }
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
