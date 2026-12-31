import type { ListRowBounds } from './list-viewport'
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

/** A single file can be reviewed in bounded pages when the stack is full. */
export async function preparePagedDiffFile(
  file: ReviewFile,
  complete: boolean,
  active: () => boolean,
) {
  const path = reviewPath(file.patch)
  const lines = await parseGitReviewDiff(file.patch, active, path, file.language)
  if (!lines) return null
  const rows = await collapseReviewContext(lines, complete, active)
  if (!rows || !active()) return null
  let rawLines: string[] | undefined
  if (!rows.length) {
    const raw = (file.patch || 'No text diff available.').replace(/\n$/, '')
    rawLines = []
    let start = 0
    while (start <= raw.length) {
      if (!active()) return null
      const end = raw.indexOf('\n', start)
      rawLines.push(raw.slice(start, end < 0 ? raw.length : end))
      if (end < 0) break
      start = end + 1
      if (rawLines.length % 512 === 0) await new Promise<void>((resolve) => setTimeout(resolve, 0))
    }
  }
  const count = rawLines?.length ?? rows.length
  return {
    // Commit history passes a DiffFile from the bounded stack. Its omission
    // and truncation flags belong only to that stack, never to this file.
    file: { ...file, path, lines, rows, rawLines, omitted: false, truncated: false },
    pages: Math.max(1, Math.ceil(count / (REVIEW_LINE_LIMIT - 1))),
  }
}

export function diffFilePage(
  prepared: NonNullable<Awaited<ReturnType<typeof preparePagedDiffFile>>>,
  page: number,
): DiffFile {
  const size = REVIEW_LINE_LIMIT - 1
  const start = Math.max(0, Math.min(page, prepared.pages - 1)) * size
  return {
    ...prepared.file,
    rows: prepared.file.rows.slice(start, start + size),
    rawLines: prepared.file.rawLines?.slice(start, start + size),
    truncated: prepared.pages > 1,
  }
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
    const path = reviewPath(file.patch)
    const lines = await parseGitReviewDiff(file.patch, active, path, file.language)
    if (!lines) return null
    const rows = await collapseReviewContext(lines, complete, active)
    if (!rows) return null
    const raw = rows.length
      ? undefined
      : (file.patch || 'No text diff available.').replace(/\n$/, '').split('\n', remaining + 1)
    const count = raw?.length ?? rows.length
    result.push({
      ...file,
      path,
      lines,
      rows: rows.length > remaining ? rows.slice(0, remaining) : rows,
      rawLines: raw?.slice(0, remaining),
      truncated: count > remaining,
    })
    remaining = Math.max(0, remaining - count)
  }
  return active() ? result : null
}

// The existing gap occupies one slot that its replacement can reuse.
export function gapCapacity(files: readonly DiffFile[]) {
  const used = files.reduce(
    (sum, item) => (item.omitted ? sum : sum + 1 + (item.rawLines?.length ?? item.rows.length)),
    0,
  )
  return REVIEW_LINE_LIMIT - used + 1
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
  const capacity = gapCapacity(files)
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

export function stickyFile(
  stack: ReturnType<typeof diffStack>,
  frames: ReadonlyMap<string, ListRowBounds>,
  top: number,
  y: number,
) {
  const item = stack.items[top]
  if (!item || y <= 0) return null
  if (item.row === 'header' && (frames.get(item.key)?.y ?? y) >= y) return null
  const next = stack.headers[item.index + 1]
  const frame = next === undefined ? undefined : frames.get(stack.items[next]!.key)
  const offset = frame ? Math.min(0, frame.y - y - frame.height) : 0
  return { index: item.index, offset }
}
