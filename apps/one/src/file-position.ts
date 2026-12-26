export type FilePosition = { id: string } & (
  | { line: number; column: number }
  | { heading: string }
)

function headingSlug(text: string) {
  return text.toLowerCase().replace(/[^\p{L}\p{N}\s-]/gu, '')
    .replace(/[\s-]+/g, '-').replace(/^-|-$/g, '')
}

export function markdownHeadingLine(text: string, fragment: string): number | undefined {
  const target = headingSlug(fragment)
  if (!target) return
  const duplicates = new Map<string, number>()
  const lines = text.split('\n')
  for (const [index, line] of lines.entries()) {
    const heading = /^\s*#{1,6}\s+(.*)$/.exec(line)?.[1]
    if (!heading) continue
    const base = headingSlug(heading)
    if (!base) continue
    const duplicate = duplicates.get(base) ?? 0
    const slug = duplicate ? `${base}-${duplicate}` : base
    if (slug === target) return index + 1
    duplicates.set(base, duplicate + 1)
  }
}

/** Match the desktop finder's optional :line[:column] suffix. */
export function splitFilePosition(value: string): {
  path: string
  line?: number
  column?: number
} {
  const query = value.replace(/:+$/, '')
  const separator = query.lastIndexOf(':')
  if (separator < 0) return { path: query }
  const last = query.slice(separator + 1)
  if (!/^\d+$/.test(last)) return { path: query }
  const number = (text: string) => {
    const value = Number(text)
    return Number.isSafeInteger(value) ? value : undefined
  }
  const head = query.slice(0, separator)
  const previous = head.lastIndexOf(':')
  if (previous >= 0 && /^\d+$/.test(head.slice(previous + 1)))
    return {
      path: head.slice(0, previous),
      line: number(head.slice(previous + 1)),
      column: number(last),
    }
  return { path: head, line: number(last) }
}

export function goToFileLine(input: string, text: string) {
  const match = /^(\d+)(?::(\d*))?$/.exec(input.trim())
  if (!match) return null
  const line = Number(match[1])
  const column = match[2] ? Number(match[2]) : undefined
  if (!Number.isSafeInteger(line) || line < 1 ||
      (column !== undefined && (!Number.isSafeInteger(column) || column < 1))) return null
  let start = 0
  for (let row = 1; row < line; row++) {
    const next = text.indexOf('\n', start)
    if (next < 0) return null
    start = next + 1
  }
  if (column !== undefined) {
    const offset = start + filePositionOffset(text.slice(start), 1, column)
    return { line, start: offset, end: offset }
  }
  const newline = text.indexOf('\n', start)
  return { line, start, end: newline < 0 ? text.length : newline }
}

/** Desktop columns count Unicode characters; DOM selection uses UTF-16 offsets. */
export function filePositionOffset(text: string, line: number, column: number): number {
  let start = 0
  for (let row = 1; row < Math.max(1, line); row++) {
    const next = text.indexOf('\n', start)
    if (next < 0) return text.length
    start = next + 1
  }
  const end = text.indexOf('\n', start)
  const limit = end < 0 ? text.length : end
  let offset = start
  for (let count = 1; count < Math.max(1, column) && offset < limit; count++) {
    const point = text.codePointAt(offset)!
    offset += point > 0xffff ? 2 : 1
  }
  return offset
}
