import type { ReviewFile } from './workspace-review-data'
import type { ReviewSelection, ReviewTreePosition } from './review-navigation'

export type ReviewTreeRow =
  | { kind: 'directory'; key: string; path: string; name: string; depth: number; expanded: boolean }
  | { kind: 'file'; key: string; index: number; name: string; depth: number }

export function selectReviewFile(
  files: readonly ReviewFile[],
  path: string | null | undefined,
): string | null {
  return files.find((file) => file.label === path)?.label ?? files[0]?.label ?? null
}

/** An explicit Git-panel target wins over a previously visited file. */
export function initialReviewSelection(
  files: readonly ReviewFile[],
  path: string | null | undefined,
  saved: ReviewSelection | null | undefined,
): ReviewSelection {
  if (path != null) return { label: selectReviewFile(files, path), index: 0 }
  return saved ?? { label: selectReviewFile(files, null), index: 0 }
}

export function restoreReviewCursor(
  rows: readonly ReviewTreeRow[],
  saved: ReviewTreePosition | null | undefined,
  filter: string,
  path?: string | null,
) {
  if (!saved || path || filter !== saved.filter) return null
  return rows.some(row => row.key === saved.cursor) ? saved : null
}

// Wait for both native layout callbacks before restoring. The first scroll
// event can report zero before the list has its content size.
export function reviewTreeScroll(initialOffset: number) {
  let pending = initialOffset
  return (viewport: number, content: number) => {
    if (pending <= 0 || viewport <= 0 || content <= 0) return null
    const y = Math.min(pending, Math.max(0, content - viewport))
    pending = 0
    return y
  }
}

export function reviewDirectories(files: readonly ReviewFile[]): Set<string> {
  const result = new Set<string>()
  for (const file of files) {
    const parts = file.label.split('/')
    for (let index = 1; index < parts.length; index++) result.add(parts.slice(0, index).join('/'))
  }
  return result
}

// Match review_diff_tree_rows in the Rust desktop. Unicode case folding
// can interleave children of distinct directories on case-sensitive hosts.
function reviewPathKey(path: string) {
  return path.replace(/[A-Z]/g, (letter) => letter.toLowerCase())
}

export function initialReviewFilter(
  files: readonly ReviewFile[],
  path: string | null | undefined,
  saved = '',
) {
  if (path && files.some((file) => file.label === path) &&
      !reviewPathKey(path).includes(reviewPathKey(saved.trim()))) return ''
  return saved
}

// Rust compares UTF-8 paths in scalar order. JS compares UTF-16 code units.
function comparePaths(left: string, right: string) {
  const length = Math.min(left.length, right.length)
  for (let i = 0; i < length; i++) {
    const difference = left.codePointAt(i)! - right.codePointAt(i)!
    if (difference) return difference
  }
  return left.length - right.length
}

export function reviewTreeRows(
  files: readonly ReviewFile[],
  expanded: ReadonlySet<string>,
  query: string,
): ReviewTreeRow[] {
  const filter = reviewPathKey(query.trim())
  const indexes = files
    .map((file, index) => ({ file, index, key: reviewPathKey(file.label) }))
    .filter(({ key }) => !filter || key.includes(filter))
  indexes.sort((a, b) => comparePaths(a.key, b.key))
  const rows: ReviewTreeRow[] = []
  const occurrences = new Map<string, number>()
  const seen = new Set<string>()
  for (const { file, index } of indexes) {
    const parts = file.label.split('/')
    let visible = true
    for (let depth = 0; depth < parts.length - 1; depth++) {
      const path = parts.slice(0, depth + 1).join('/')
      const open = Boolean(filter) || expanded.has(path)
      if (!seen.has(path)) {
        seen.add(path)
        rows.push({
          kind: 'directory',
          key: `dir:${path}`,
          path,
          name: parts[depth]!,
          depth,
          expanded: open,
        })
      }
      if (!open) {
        visible = false
        break
      }
    }
    if (visible) {
      const occurrence = occurrences.get(file.label) ?? 0
      occurrences.set(file.label, occurrence + 1)
      rows.push({
        kind: 'file',
        key: `file:${occurrence}:${file.label}`,
        index,
        name: parts.at(-1) ?? file.label,
        depth: parts.length - 1,
      })
    }
  }
  return rows
}

export function reconcileReviewDirectories(
  previous: ReadonlySet<string>,
  expanded: ReadonlySet<string>,
  next: ReadonlySet<string>,
): Set<string> {
  return new Set([...next].filter((path) => expanded.has(path) || !previous.has(path)))
}

export function reviewCursorIndex(
  rows: readonly ReviewTreeRow[],
  cursor: string | null,
  selected: number,
) {
  const previous = rows.findIndex((row) => row.key === cursor)
  if (previous >= 0) return previous
  const file = rows.findIndex((row) => row.kind === 'file' && row.index === selected)
  return file >= 0 ? file : rows.length ? 0 : -1
}

export function reviewSelectionIndex(
  files: readonly ReviewFile[],
  selected: { label: string | null; index: number },
) {
  if (files[selected.index]?.label === selected.label) return selected.index
  const found = files.findIndex((file) => file.label === selected.label)
  return found >= 0 ? found : files.length ? 0 : -1
}

export function reviewTreeKey(
  rows: readonly ReviewTreeRow[],
  index: number,
  key: string,
) {
  const row = rows[index]
  if (!row) return null
  switch (key) {
    case 'Enter':
    case ' ':
      return 'activate'
    case 'ArrowUp':
      return Math.max(0, index - 1)
    case 'ArrowDown':
      return Math.min(rows.length - 1, index + 1)
    case 'Home':
      return 0
    case 'End':
      return rows.length - 1
    case 'ArrowLeft':
      if (row.kind === 'directory' && row.expanded) return 'activate'
      for (let i = index - 1; i >= 0; i--) {
        const parent = rows[i]!
        if (parent.kind === 'directory' && parent.depth < row.depth) return i
      }
      return 'stay'
    case 'ArrowRight':
      if (row.kind !== 'directory') return 'stay'
      if (!row.expanded) return 'activate'
      return rows[index + 1]?.depth > row.depth ? index + 1 : 'stay'
    default:
      return null
  }
}

export function reviewRowAlignment(
  index: number,
  rowHeight: number,
  viewport: { y: number; height: number },
) {
  const top = index * rowHeight
  if (viewport.height <= 0 || top < viewport.y) return 0
  if (top + rowHeight > viewport.y + viewport.height) return 1
  return null
}
