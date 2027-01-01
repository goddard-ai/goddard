import type { DiffLine } from './diff-presentation'
import { reopenContext } from './git-review-context'
import { REVIEW_LINE_LIMIT, gapCapacity, type DiffFile, type diffStack } from './git-diff-stack'
import type { ReviewFile } from './workspace-review-data'

/** A content-based position, kept in memory within a review owner and source. */
export type ReviewScrollAnchor = {
  label: string
  index: number
  line: Pick<DiffLine, 'kind' | 'text' | 'oldLine' | 'newLine'> | null
  viewOffset?: number
  pageHeader?: boolean
  visibleContext?: boolean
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

function sameLine(candidate: DiffLine | undefined, line: NonNullable<ReviewScrollAnchor['line']>) {
  return candidate?.kind === line.kind && candidate.oldLine === line.oldLine &&
    candidate.newLine === line.newLine && candidate.text === line.text
}

// An earlier hunk can shift the patch index without changing the file line.
// Resolve this once during async preparation, never by scanning from render.
export async function relocateReviewLine(
  file: DiffFile | undefined,
  anchor: ReviewScrollAnchor | null | undefined,
  active: () => boolean,
) {
  const line = anchor?.line
  const index = anchor?.lineIndex
  if (!file || !anchor || file.label !== anchor.label || !line ||
      index === undefined || !Number.isSafeInteger(index) || index < 0 ||
      (line.oldLine === null && line.newLine === null) || sameLine(file.lines[index], line))
    return anchor

  let found = -1
  for (let i = 0; i < file.lines.length; i++) {
    if (i && i % 2048 === 0) await new Promise<void>(resolve => setTimeout(resolve, 0))
    if (!active()) return null
    if (!sameLine(file.lines[i], line)) continue
    if (found !== -1) return anchor
    found = i
  }
  return found < 0 ? anchor : { ...anchor, lineIndex: found }
}

/** Resolve only an unambiguous unchanged line; otherwise return the file header. */
export function anchorRowIndex(file: DiffFile, anchor: ReviewScrollAnchor): number | null {
  const found = anchor.lineIndex
  if (!anchor.line || found === undefined || !Number.isSafeInteger(found) || found < 0 ||
      !sameLine(file.lines[found], anchor.line)) return null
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

// A refreshed patch can move a large file to another index. Resolve its
// identity in the full tree before narrowing the review to one page.
export function initialReviewPage(
  files: readonly ReviewFile[],
  selected: number,
  file: DiffFile,
  saved?: ReviewScrollAnchor | null,
): { page: number; anchor: ReviewScrollAnchor | null } {
  if (!saved || saved.label !== file.label || anchorFileIndex(files, saved) !== selected)
    return { page: 0, anchor: null }
  const anchor = { ...saved, index: selected }
  const row = anchor.raw && file.rawLines?.[anchor.raw.index] === anchor.raw.text
    ? anchor.raw.index
    : anchorRowIndex(file, anchor)
  return { page: Math.floor((row ?? 0) / (REVIEW_LINE_LIMIT - 1)), anchor }
}

function landingFile(files: DiffFile[], anchor: ReviewScrollAnchor, fileIndex?: number) {
  if (fileIndex === undefined) return anchorFileIndex(files, anchor)
  return anchor.index === fileIndex && anchor.label === files[0]?.label ? 0 : -1
}

export function restoreReviewContext(
  files: DiffFile[],
  anchor?: ReviewScrollAnchor | null,
  fileIndex?: number,
) {
  if (!anchor?.visibleContext || anchor.line?.kind !== 'context' || anchor.lineIndex === undefined)
    return files
  const index = landingFile(files, anchor, fileIndex)
  const file = files[index]
  if (!file) return files
  const row = anchorRowIndex(file, anchor)
  if (row === null || file.rows[row]?.kind !== 'gap') return files
  const rows = reopenContext(file.rows, file.lines, row, anchor.lineIndex, gapCapacity(files))
  if (!rows) return files
  const restored = files.slice()
  restored[index] = { ...file, rows }
  return restored
}

export function reviewLanding(
  files: DiffFile[],
  headers: readonly number[],
  selected: number,
  anchor?: ReviewScrollAnchor | null,
  fileIndex?: number,
  pageOffset = 0,
) {
  const fallback = { index: headers[selected], viewOffset: 0 }
  if (!anchor) return fallback
  const index = landingFile(files, anchor, fileIndex)
  const header = headers[index]
  const file = files[index]
  if (header === undefined || !file) return fallback
  const viewOffset = anchor.viewOffset ?? 0
  if (anchor.raw) {
    const row = anchor.raw.index - pageOffset
    if (file.rawLines?.[row] === anchor.raw.text)
      return { index: anchor.pageHeader ? header : header + row + 1, viewOffset }
  } else if (anchor.line) {
    const row = anchorRowIndex(file, anchor)
    if (row !== null) return { index: anchor.pageHeader ? header : header + row + 1, viewOffset }
  } else return { index: header, viewOffset }
  return { index: header, viewOffset: 0 }
}

export function reviewAnchor(
  file: DiffFile,
  item: ReturnType<typeof diffStack>['items'][number],
  viewOffset: number,
  fileIndex = item.index,
  pageOffset = 0,
): ReviewScrollAnchor {
  const anchor = { label: file.label, index: fileIndex, viewOffset, line: null }
  if (item.row === 'header') {
    if (!pageOffset) return anchor
    // A paged file repeats its header. Validate the first line on this
    // page before returning to that copy of the header after a refresh.
    const start = pageStartAnchor(file, fileIndex, 0, file.rows.length)
    if (!start) return anchor
    if (start.raw) start.raw.index += pageOffset
    return { ...start, pageHeader: true, viewOffset }
  }
  if (item.row === 'raw') {
    const row = Number(item.key.slice(item.key.lastIndexOf(':') + 1))
    return { ...anchor, raw: { index: pageOffset + row, text: item.raw! } }
  }
  const lineIndex =
    item.row.kind === 'line'
      ? Number(item.row.key.slice(5))
      : item.row.start < item.row.end
        ? item.row.start
        : -1
  const line = file.lines[lineIndex]
  if (!line) return { ...anchor, viewOffset: 0 }
  return {
    ...anchor,
    visibleContext: item.row.kind === 'line' && line.kind === 'context',
    lineIndex,
    line: { kind: line.kind, text: line.text, oldLine: line.oldLine, newLine: line.newLine },
  }
}
