import { reviewPath, type ReviewFile } from './workspace-review-data'
import type { DiffLine } from './diff-presentation'
import { parseGitReviewDiff } from './git-review-diff'
import { collapseReviewContext, type ReviewRow } from './git-review-context'

export type DiffFile = ReviewFile & { path: string | null; lines: DiffLine[]; rows: ReviewRow[] }

export async function prepareDiffFiles(
  files: readonly ReviewFile[],
  complete: boolean,
  active: () => boolean,
) {
  const result: DiffFile[] = []
  for (const file of files) {
    if (!active()) return null
    const lines = await parseGitReviewDiff(file.patch, active)
    if (!lines) return null
    const rows = await collapseReviewContext(lines, complete, active)
    if (!rows) return null
    result.push({ ...file, path: reviewPath(file.patch), lines, rows })
    if (result.length % 64 === 0) await new Promise<void>((resolve) => setTimeout(resolve, 0))
  }
  return active() ? result : null
}

type Item = { index: number; key: string; row: ReviewRow | 'header' | 'raw' }
export function diffStack(files: DiffFile[], collapsed: ReadonlySet<number> = new Set()) {
  const headers: number[] = []
  const items: Item[] = []
  files.forEach((file, index) => {
    headers.push(items.length)
    items.push({ index, key: index + ':header', row: 'header' })
    if (collapsed.has(index)) return
    if (!file.rows.length) items.push({ index, key: index + ':raw', row: 'raw' })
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
