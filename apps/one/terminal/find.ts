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
    const line = rows
      .slice(first, last + 1)
      .join('')
      .trimEnd()
    let row = last
    let base = line.length - rows[last].trimEnd().length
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

// Results are disjoint and ordered. Include matches that start offscreen and
// continue through the viewport, even when both endpoints are outside it.
export function visibleTerminalMatches(
  matches: readonly TerminalMatch[],
  first: number,
  last: number,
) {
  let low = 0
  let high = matches.length
  while (low < high) {
    const mid = (low + high) >>> 1
    if (matches[mid].end.row < first) low = mid + 1
    else high = mid
  }
  let end = low
  while (end < matches.length && matches[end].start.row <= last) end++
  return matches.slice(low, end)
}
