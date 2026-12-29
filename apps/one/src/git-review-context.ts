import type { DiffLine } from './diff-presentation'

export type ReviewLine = { kind: 'line'; key: string; line: DiffLine }
export type ReviewGap = {
  kind: 'gap'
  key: string
  start: number
  end: number
  position: 'leading' | 'between' | 'trailing'
  missing?: number
}
export type ReviewRow = ReviewLine | ReviewGap
export type ExpansionDirection = 'start' | 'end' | 'both' | 'all'

export function gapAction(
  direction: Exclude<ExpansionDirection, 'all'>,
  shiftKey: boolean,
): ExpansionDirection {
  return shiftKey ? 'all' : direction
}

const lineRow = (lines: readonly DiffLine[], index: number): ReviewLine => ({
  kind: 'line',
  key: `line:${index}`,
  line: lines[index]!,
})
const positionedHunk = (line: DiffLine) =>
  line.kind === 'hunk' ? /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line.text) : null

/** Retain hidden rows by index so expansion never rereads a changing checkout. */
export async function collapseReviewContext(
  lines: readonly DiffLine[],
  completeContext: boolean,
  active: () => boolean,
): Promise<ReviewRow[] | null> {
  let lastChange = -1
  for (let i = 0; i < lines.length; i++) {
    if (!active()) return null
    if (lines[i]!.kind === 'add' || lines[i]!.kind === 'remove') lastChange = i
    if (i > 0 && i % 512 === 0) await new Promise<void>((resolve) => setTimeout(resolve, 0))
  }
  const rows: ReviewRow[] = []
  let sawChange = false
  let oldNext = 1
  let newNext = 1
  for (let i = 0; i < lines.length;) {
    if (!active()) return null
    if (i > 0 && i % 512 === 0) await new Promise<void>((resolve) => setTimeout(resolve, 0))
    const line = lines[i]!
    const hunk = positionedHunk(line)
    if (hunk) {
      if (!completeContext) {
        const missing = Math.max(0, Number(hunk[1]) - oldNext, Number(hunk[2]) - newNext)
        if (missing)
          rows.push({
            kind: 'gap',
            key: `missing:${i}`,
            start: i,
            end: i,
            position: sawChange ? 'between' : 'leading',
            missing,
          })
      }
      oldNext = Number(hunk[1])
      newNext = Number(hunk[2])
      i++
      continue
    }
    if (line.kind !== 'context' || !completeContext) {
      rows.push(lineRow(lines, i))
      if (line.kind === 'add' || line.kind === 'remove') sawChange = true
      if (line.oldLine !== null) oldNext = line.oldLine + 1
      if (line.newLine !== null) newNext = line.newLine + 1
      i++
      continue
    }
    const start = i
    while (i < lines.length && lines[i]!.kind === 'context') {
      const context = lines[i]!
      if (context.oldLine !== null) oldNext = context.oldLine + 1
      if (context.newLine !== null) newNext = context.newLine + 1
      i++
      if (i % 512 === 0) {
        await new Promise<void>((resolve) => setTimeout(resolve, 0))
        if (!active()) return null
      }
    }
    const laterChange = lastChange >= i
    const keepStart = sawChange ? Math.min(3, i - start) : 0
    const keepEnd = laterChange ? Math.min(3, i - start - keepStart) : 0
    const hiddenStart = start + keepStart
    const hiddenEnd = i - keepEnd
    if ((!sawChange && !laterChange) || hiddenEnd - hiddenStart <= 1) {
      for (let at = start; at < i; at++) rows.push(lineRow(lines, at))
      continue
    }
    for (let at = start; at < hiddenStart; at++) rows.push(lineRow(lines, at))
    rows.push({
      kind: 'gap',
      key: `gap:${hiddenStart}`,
      start: hiddenStart,
      end: hiddenEnd,
      position: !sawChange ? 'leading' : !laterChange ? 'trailing' : 'between',
    })
    for (let at = hiddenEnd; at < i; at++) rows.push(lineRow(lines, at))
  }
  return active() ? rows : null
}

export function expandReviewGap(
  rows: readonly ReviewRow[],
  lines: readonly DiffLine[],
  key: string,
  direction: ExpansionDirection,
  capacity = Infinity,
): ReviewRow[] {
  const index = rows.findIndex((row) => row.key === key)
  const gap = rows[index]
  if (!gap || gap.kind !== 'gap' || gap.missing || gap.end <= gap.start) return [...rows]
  const count = gap.end - gap.start
  const requested = direction === 'all' ? count : Math.min(count, direction === 'both' ? 200 : 100)
  // A partial expansion still needs one row for the remaining gap.
  const amount = Math.min(requested, capacity >= count ? count : Math.max(0, capacity - 1))
  const side =
    direction === 'all'
      ? gap.position === 'leading'
        ? 'end'
        : gap.position === 'trailing'
          ? 'start'
          : 'both'
      : direction
  const fromStart = side === 'start' ? amount : side === 'both' ? Math.ceil(amount / 2) : 0
  const fromEnd = amount - fromStart
  const replacement: ReviewRow[] = []
  for (let at = gap.start; at < gap.start + fromStart; at++) replacement.push(lineRow(lines, at))
  if (amount < count)
    replacement.push({ ...gap, start: gap.start + fromStart, end: gap.end - fromEnd })
  for (let at = gap.end - fromEnd; at < gap.end; at++) replacement.push(lineRow(lines, at))
  return [...rows.slice(0, index), ...replacement, ...rows.slice(index + 1)]
}

// Reopen at most one normal chunk on each side of a remembered line. A
// Shift-expanded file can contain far more context than fits in a new stack.
export function reopenContext(
  rows: readonly ReviewRow[],
  lines: readonly DiffLine[],
  index: number,
  target: number,
  capacity: number,
): ReviewRow[] | null {
  const gap = rows[index]
  if (!gap || gap.kind !== 'gap' || gap.missing || target < gap.start || target >= gap.end)
    return null
  const count = gap.end - gap.start
  const limit = Math.min(200, capacity)
  let start = gap.start
  let end = gap.end
  if (count > limit) {
    // Reserve room for each remaining gap. At an edge only one is needed.
    if (limit < 2) return null
    if (target - gap.start < Math.floor(limit / 2)) {
      end = start + limit - 1
    } else if (gap.end - 1 - target < Math.ceil(limit / 2)) {
      start = end - limit + 1
    } else {
      if (limit < 3) return null
      start = target - Math.floor((limit - 2) / 2)
      end = start + limit - 2
    }
  }
  const replacement: ReviewRow[] = []
  if (start > gap.start)
    replacement.push({
      ...gap,
      end: start,
      position: gap.position === 'leading' ? 'leading' : 'between',
    })
  for (let at = start; at < end; at++) replacement.push(lineRow(lines, at))
  if (end < gap.end)
    replacement.push({
      ...gap,
      key: 'gap:' + end,
      start: end,
      position: gap.position === 'trailing' ? 'trailing' : 'between',
    })
  return [...rows.slice(0, index), ...replacement, ...rows.slice(index + 1)]
}
