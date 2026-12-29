// Offsets address the text nodes of a WTerm row, in UTF-16 units for DOM Range.
type Point = { row: number; offset: number }
export type TerminalMatch = { start: Point; end: Point }
const limit = 20_000

function reverse(text: string) {
  return Array.from(text).reverse().join('')
}

export function findTerminalMatches(rows: readonly string[], query: string) {
  const matches: TerminalMatch[] = []
  if (!query || /[\r\n]/.test(query)) return { matches, limited: false }
  // Rust searches backwards, so "aa" in "aaa" starts at column 1.
  const pattern = new RegExp(reverse(query).replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'giu')
  let last = rows.length - 1
  while (last >= 0) {
    let first = last
    // WTerm pads short rows with spaces and does not expose wrap flags.
    // Only join rows whose final display cell is occupied.
    while (first > 0 && rows[first - 1] && !rows[first - 1].endsWith(' ')) first--
    const joined = rows.slice(first, last + 1).join('')
    let row = last
    let base = joined.length - rows[last].length
    // Only ASCII spaces pad the final row. Unicode spaces occupy real cells.
    let length = joined.length
    while (length > base && joined[length - 1] === ' ') length--
    const line = joined.slice(0, length)
    function point(index: number) {
      while (row > first && index < base) base -= rows[--row].length
      return { row, offset: index - base }
    }
    for (const match of reverse(line).matchAll(pattern)) {
      if (matches.length === limit) return { matches: matches.reverse(), limited: true }
      const end = line.length - match.index
      const tail = point(end - 1)
      matches.push({
        end: { ...tail, offset: tail.offset + 1 },
        start: point(end - match[0].length),
      })
    }
    last = first - 1
  }
  return { matches: matches.reverse(), limited: false }
}

export function terminalMatchIndex(count: number, current: number | null, steps: number) {
  if (!count) return null
  const base = Math.min(current ?? count - 1, count - 1)
  return (((base + steps) % count) + count) % count
}

export type TerminalSearchRequest = { rows: string[]; query: string; revision: number }

// Transfer one buffer instead of cloning up to 20,000 nested match objects
// onto the renderer thread. Only visible hits need DOM coordinates there.
export function searchTerminal({ rows, query, revision }: TerminalSearchRequest) {
  const { matches, limited } = findTerminalMatches(rows, query)
  const offsets = new Uint32Array(matches.length * 4)
  for (let i = 0; i < matches.length; i++) {
    const { start, end } = matches[i]
    offsets[i * 4] = start.row
    offsets[i * 4 + 1] = start.offset
    offsets[i * 4 + 2] = end.row
    offsets[i * 4 + 3] = end.offset
  }
  return { offsets, count: matches.length, limited, revision }
}

export type TerminalSearchResult = ReturnType<typeof searchTerminal>

export function terminalMatchAt({ offsets }: TerminalSearchResult, index: number): TerminalMatch {
  const i = index * 4
  return {
    start: { row: offsets[i], offset: offsets[i + 1] },
    end: { row: offsets[i + 2], offset: offsets[i + 3] },
  }
}

// Results are disjoint and ordered. Include matches that start offscreen and
// continue through the viewport, even when both endpoints are outside it.
export function visibleTerminalMatches(
  { offsets, count }: TerminalSearchResult,
  first: number,
  last: number,
) {
  let low = 0
  let high = count
  while (low < high) {
    const mid = (low + high) >>> 1
    if (offsets[mid * 4 + 2] < first) low = mid + 1
    else high = mid
  }
  let end = low
  while (end < count && offsets[end * 4] <= last) end++
  return { start: low, end }
}
