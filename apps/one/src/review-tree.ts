import type { ReviewFile } from './workspace-review-data'

export type ReviewTreeRow =
  | { kind: 'directory'; key: string; path: string; name: string; depth: number; expanded: boolean }
  | { kind: 'file'; key: string; index: number; name: string; depth: number }

export function selectReviewFile(
  files: readonly ReviewFile[],
  path: string | null | undefined,
): string | null {
  return files.find((file) => file.label === path)?.label ?? files[0]?.label ?? null
}

export function reviewDirectories(files: readonly ReviewFile[]): Set<string> {
  const result = new Set<string>()
  for (const file of files) {
    const parts = file.label.split('/')
    for (let index = 1; index < parts.length; index++) result.add(parts.slice(0, index).join('/'))
  }
  return result
}

export function reviewTreeRows(
  files: readonly ReviewFile[],
  expanded: ReadonlySet<string>,
  query: string,
): ReviewTreeRow[] {
  const filter = query.trim().toLowerCase()
  const indexes = files
    .map((file, index) => ({ file, index }))
    .filter(({ file }) => !filter || file.label.toLowerCase().includes(filter))
  indexes.sort((a, b) => {
    const left = a.file.label.toLowerCase()
    const right = b.file.label.toLowerCase()
    return left < right ? -1 : left > right ? 1 : 0
  })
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
