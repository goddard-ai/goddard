import { reviewPath, type ReviewFile } from './workspace-review-data'
import type { DiffLine } from './diff-presentation'
import { parseGitReviewDiff } from './git-review-diff'
import { collapseReviewContext, type ReviewRow } from './git-review-context'

export type CommitFile = ReviewFile & { path: string | null; lines: DiffLine[]; rows: ReviewRow[] }

export async function prepareCommitFiles(
  files: ReviewFile[],
  complete: boolean,
  active: () => boolean,
) {
  const result: CommitFile[] = []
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
export function commitStack(files: CommitFile[], collapsed: ReadonlySet<number>) {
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
