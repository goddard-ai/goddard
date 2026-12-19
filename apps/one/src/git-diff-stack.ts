import { reviewPath, type ReviewFile } from './workspace-review-data'
import type { DiffLine } from './diff-presentation'
import { parseGitReviewDiff } from './git-review-diff'
import {
  expandReviewGap,
  type ExpansionDirection,
  collapseReviewContext,
  type ReviewRow,
} from './git-review-context'

export const REVIEW_LINE_LIMIT = 50_000
export type DiffFile = ReviewFile & {
  truncated?: boolean
  omitted?: boolean
  rawLines?: string[]
  path: string | null
  lines: DiffLine[]
  rows: ReviewRow[]
}

export async function prepareDiffFiles(
  files: readonly ReviewFile[],
  complete: boolean,
  active: () => boolean,
) {
  const result: DiffFile[] = []
  let remaining = REVIEW_LINE_LIMIT
  for (const file of files) {
    if (!active()) return null
    if (result.length && result.length % 64 === 0)
      await new Promise<void>((resolve) => setTimeout(resolve, 0))
    if (!remaining) {
      result.push({ ...file, path: null, lines: [], rows: [], omitted: true, truncated: true })
      continue
    }
    remaining-- // File header
    const lines = await parseGitReviewDiff(file.patch, active)
    if (!lines) return null
    const rows = await collapseReviewContext(lines, complete, active)
    if (!rows) return null
    const raw = rows.length
      ? undefined
      : (file.patch || 'No text diff available.').replace(/\n$/, '').split('\n', remaining + 1)
    const count = raw?.length ?? rows.length
    result.push({
      ...file,
      path: reviewPath(file.patch),
      lines,
      rows: rows.length > remaining ? rows.slice(0, remaining) : rows,
      rawLines: raw?.slice(0, remaining),
      truncated: count > remaining,
    })
    remaining = Math.max(0, remaining - count)
  }
  return active() ? result : null
}

export function expandDiffFile(
  files: DiffFile[],
  index: number,
  key: string,
  direction: ExpansionDirection,
) {
  const file = files[index]
  const gap = file?.rows.find((row) => row.key === key)
  if (!file || gap?.kind !== 'gap' || gap.missing) return files
  const used = files.reduce(
    (sum, item) => (item.omitted ? sum : sum + 1 + (item.rawLines?.length ?? item.rows.length)),
    0,
  )
  const capacity = REVIEW_LINE_LIMIT - used + 1
  const rows = expandReviewGap(file.rows, file.lines, key, direction, capacity)
  const next = files.slice()
  next[index] = {
    ...file,
    rows,
    truncated:
      file.truncated ||
      (capacity <= 1 && gap.end - gap.start > 1) ||
      (direction === 'all' && capacity < gap.end - gap.start),
  }
  return next
}

type Item = { raw?: string; index: number; key: string; row: ReviewRow | 'header' | 'raw' }
export function diffStack(files: DiffFile[], collapsed: ReadonlySet<number> = new Set()) {
  const headers: number[] = []
  const items: Item[] = []
  files.forEach((file, index) => {
    if (file.omitted) return
    headers.push(items.length)
    items.push({ index, key: index + ':header', row: 'header' })
    if (collapsed.has(index)) return
    file.rawLines?.forEach((raw, i) =>
      items.push({ index, key: index + ':raw:' + i, row: 'raw', raw }),
    )
    for (const row of file.rows) items.push({ index, key: index + ':' + row.key, row })
  })
  return { items, headers }
}

// The range can include overscan. Advance through measured rows to find the viewport top.
export function stickyFile(
  stack: ReturnType<typeof diffStack>,
  frames: ReadonlyMap<number, number>,
  first: number,
  y: number,
) {
  let top = first
  while (top > 0 && (frames.get(top) ?? y) > y && frames.has(top - 1)) top--
  while ((frames.get(top + 1) ?? Infinity) <= y) top++
  const item = stack.items[top]
  if (!item || y <= 0) return null
  if (item.row === 'header' && (frames.get(top) ?? y) >= y) return null
  const next = stack.headers[item.index + 1]
  const offset = next === undefined ? 0 : Math.min(0, (frames.get(next) ?? Infinity) - y - 36)
  return { index: item.index, offset }
}
