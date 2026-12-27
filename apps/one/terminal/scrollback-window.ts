import { historyRows } from './scrollback'

// Called by the @wterm/dom renderer patch. Its rows run oldest to newest,
// whereas Ghostty indexes backwards starting just above the live viewport.
export function scrollbackWindow<Row extends { isEqualNode(other: Row): boolean }>(
  count: number,
  previous: number,
  rows: readonly Row[],
  build: (offset: number) => Row,
) {
  const size = Math.min(count, historyRows)
  const growth = count - previous
  const delta = (append: number) => ({ drop: rows.length + append - size, append })
  if (!size || !rows.length || growth >= size) return delta(size)
  if (growth >= 0 && count < historyRows) return delta(growth)

  // Ghostty frees whole pages. A smaller (or unchanged) count can still mean
  // new output, and a large batch can grow the count despite an eviction.
  // Check the join before reusing old nodes, including their style and width.
  function matches(append: number) {
    const keep = size - append
    if (keep > rows.length || keep <= 0) return false
    const middle = Math.floor(keep / 2)
    return (
      rows[rows.length - 1]!.isEqualNode(build(append)) &&
      rows[rows.length - keep]!.isEqualNode(build(size - 1)) &&
      rows[rows.length - 1 - middle]!.isEqualNode(build(append + middle))
    )
  }
  if (growth >= 0 && matches(growth)) return delta(growth)
  // Avoid scanning an entire old buffer when output has replaced it. Most
  // page boundaries only need a few rows appended after the last paint.
  for (let append = Math.max(1, growth + 1); append < Math.min(size, 256); append++) {
    if (matches(append)) return delta(append)
  }
  return delta(size)
}
