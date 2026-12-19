import type { DiffLine } from './diff-presentation'
import type { DiffFile } from './git-diff-stack'
import type { ReviewFile } from './workspace-review-data'

/** A content-based position, kept in memory within a review owner and source. */
export type ReviewScrollAnchor = {
  label: string
  index: number
  line: Pick<DiffLine, 'kind' | 'text' | 'oldLine' | 'newLine'> | null
  lineIndex?: number
  raw?: { index: number; text: string }
}

export function anchorFileIndex(files: readonly ReviewFile[], anchor: ReviewScrollAnchor): number {
  if (files[anchor.index]?.label === anchor.label) return anchor.index
  const first = files.findIndex((file) => file.label === anchor.label)
  return first >= 0 &&
    files.findIndex((file, index) => index > first && file.label === anchor.label) < 0
    ? first
    : -1
}

/** Remember an explicit page change even if the user never scrolls that page. */
export function pageStartAnchor(
  file: DiffFile,
  fileIndex: number,
  page: number,
  pageSize: number,
): ReviewScrollAnchor | null {
  const start = page * pageSize
  if (file.rawLines) {
    const text = file.rawLines[start]
    return text === undefined
      ? null
      : { label: file.label, index: fileIndex, line: null, raw: { index: start, text } }
  }
  const end = Math.min(file.rows.length, start + pageSize)
  for (let i = start; i < end; i++) {
    const row = file.rows[i]!
    const lineIndex =
      row.kind === 'line' ? Number(row.key.slice(5)) : row.start < row.end ? row.start : -1
    const line = file.lines[lineIndex]
    if (line)
      return {
        label: file.label,
        index: fileIndex,
        lineIndex,
        line: { kind: line.kind, text: line.text, oldLine: line.oldLine, newLine: line.newLine },
      }
  }
  return null
}

/** Resolve only an unambiguous unchanged line; otherwise return the file header. */
export function anchorRowIndex(file: DiffFile, anchor: ReviewScrollAnchor): number | null {
  if (!anchor.line) return null
  const line = anchor.line
  const found = anchor.lineIndex
  if (found === undefined || !Number.isSafeInteger(found) || found < 0) return null
  const candidate = file.lines[found]
  if (
    !candidate ||
    candidate.kind !== line.kind ||
    candidate.text !== line.text ||
    candidate.oldLine !== line.oldLine ||
    candidate.newLine !== line.newLine
  )
    return null
  let low = 0
  let high = file.rows.length - 1
  while (low <= high) {
    const mid = (low + high) >>> 1
    const row = file.rows[mid]!
    const start = row.kind === 'gap' ? row.start : Number(row.key.slice(5))
    const end = row.kind === 'gap' ? row.end : start + 1
    if (found < start) high = mid - 1
    else if (found >= end) low = mid + 1
    else return mid
  }
  return null
}
