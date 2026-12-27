import { maxEditableFileUnits } from './file-size-limit'

export type FileMatch = { start: number; end: number }
const word = /[\p{Alphabetic}\p{M}\p{Nd}\p{Pc}\u200c\u200d]/u

type Options = { matchCase: boolean; wholeWord: boolean }

function firstBoundary(text: string) {
  const startsWithWord = word.test(String.fromCodePoint(text.codePointAt(0)!))
  let offset = 0
  for (const char of text) {
    if (word.test(char) !== startsWithWord) break
    offset += char.length
  }
  return offset
}

/** Literal, non-overlapping matches in UTF-16 coordinates for DOM selections. */
function* candidates(
  text: string,
  query: string,
  options: Options,
): Generator<FileMatch | null> {
  if (!query) return
  const escaped = query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const expression = new RegExp(escaped, options.matchCase ? 'gu' : 'giu')
  let retryOffset: number | undefined
  for (let match; (match = expression.exec(text));) {
    const start = match.index
    const end = start + match[0].length
    if (options.wholeWord) {
      let before = start - 1
      if (
        before > 0 &&
        text.charCodeAt(before) >= 0xdc00 &&
        text.charCodeAt(before) <= 0xdfff
      )
        before--
      const previous = start
        ? String.fromCodePoint(text.codePointAt(before)!)
        : undefined
      const next =
        end < text.length
          ? String.fromCodePoint(text.codePointAt(end)!)
          : undefined
      const first = String.fromCodePoint(text.codePointAt(start)!)
      let lastOffset = end - 1
      if (
        lastOffset > start &&
        text.charCodeAt(lastOffset) >= 0xdc00 &&
        text.charCodeAt(lastOffset) <= 0xdfff
      )
        lastOffset--
      const last = String.fromCodePoint(text.codePointAt(lastOffset)!)
      if (
        Boolean(previous && word.test(previous)) === word.test(first) ||
        word.test(last) === Boolean(next && word.test(next))
      ) {
        // A rejected hit may overlap a valid one ("a.a" in "xa.a.a").
        // Skip the initial run, which cannot contain another boundary.
        retryOffset ??= firstBoundary(match[0])
        expression.lastIndex = start + retryOffset
        yield null
        continue
      }
    }
    yield { start, end }
  }
}

export function fileMatches(
  text: string,
  query: string,
  options: Options,
  limit = 20_000,
) {
  const matches: FileMatch[] = []
  for (const match of candidates(text, query, options)) {
    if (!match) continue
    if (matches.length === limit) return { matches, limited: true }
    matches.push(match)
  }
  return { matches, limited: false }
}

/** Yield during scans so common one-character searches do not monopolize the UI. */
export async function scanFileMatches(
  text: string,
  query: string,
  options: Options,
  current: () => boolean,
  limit = 20_000,
) {
  const matches: FileMatch[] = []
  let visited = 0
  for (const match of candidates(text, query, options)) {
    if (++visited % 2048 === 0) {
      await new Promise<void>((resolve) => setTimeout(resolve, 0))
      if (!current()) return null
    }
    if (!match) continue
    if (matches.length === limit) return { matches, limited: true }
    matches.push(match)
  }
  return current() ? { matches, limited: false } : null
}

export function replaceFileMatches(
  text: string,
  matches: readonly FileMatch[],
  replacement: string,
) {
  let result = ''
  let offset = 0
  for (const match of matches) {
    result += text.slice(offset, match.start) + replacement
    offset = match.end
  }
  return result + text.slice(offset)
}

/** Build the full replacement in bounded batches, without keeping every match. */
export async function replaceAllFileMatches(
  text: string,
  query: string,
  options: Options,
  replacement: string,
  current: () => boolean,
  maxLength = maxEditableFileUnits,
) {
  let offset = 0
  let length = 0
  let visited = 0
  let count = 0
  const chunks: string[] = []
  let batch: string[] = []
  for (const match of candidates(text, query, options)) {
    if (++visited % 2048 === 0) {
      chunks.push(batch.join(''))
      batch = []
      await new Promise<void>((resolve) => setTimeout(resolve, 0))
      if (!current()) return null
    }
    if (!match) continue
    const prefix = text.slice(offset, match.start)
    length += prefix.length + replacement.length
    if (length > maxLength)
      throw new Error('The replacement would make the file too large.')
    batch.push(prefix, replacement)
    offset = match.end
    count++
  }
  const tail = text.slice(offset)
  if (length + tail.length > maxLength)
    throw new Error('The replacement would make the file too large.')
  if (!current()) return null
  chunks.push(batch.join(''), tail)
  return { text: chunks.join(''), count }
}

/** Select the first match at or after an editor offset, wrapping at the end. */
export function fileMatchAtOrAfter(
  matches: readonly FileMatch[],
  offset: number,
) {
  if (!matches.length) return 0
  let low = 0
  let high = matches.length
  while (low < high) {
    const middle = (low + high) >>> 1
    if (matches[middle]!.start < offset) low = middle + 1
    else high = middle
  }
  return low === matches.length ? 0 : low
}
