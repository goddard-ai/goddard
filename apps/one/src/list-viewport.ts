export type ListRowBounds = { y: number; height: number }

// VirtualList reports the mounted range, including overscan. Resolve the
// viewport edge only within that range, even after a jump across a long task.
export function measuredViewportTop(
  rows: readonly (string | { key: string })[],
  frames: ReadonlyMap<string, ListRowBounds>,
  range: { first: number; end: number },
  y: number,
  previous?: number,
): number | undefined {
  const first = Math.max(0, range.first)
  const end = Math.min(rows.length, range.end)
  function covers(index: number) {
    const row = rows[index]!
    const frame = frames.get(typeof row === 'string' ? row : row.key)
    // A list header may occupy the top of the viewport.
    return frame && frame.height > 0 && (index === 0 || frame.y <= y) && y < frame.y + frame.height
  }
  if (previous !== undefined && previous >= first && previous < end && covers(previous))
    return previous
  for (let index = first; index < end; index++) {
    if (covers(index)) return index
  }
  // Range, frame and scroll callbacks can arrive in any order. Don't
  // overwrite a good anchor with a speculative row in the meantime.
  return undefined
}
