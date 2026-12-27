import { diffHighlighter } from './diff-highlight'
import type { DiffLine } from './diff-presentation'

/** Parse a complete Git patch in batches; obsolete selections stop before publishing. */
export async function parseGitReviewDiff(
  patch: string,
  active: () => boolean,
  path?: string | null,
  language?: string,
): Promise<DiffLine[] | null> {
  const highlight = diffHighlighter(path, language)
  const lines: DiffLine[] = []
  let oldLine = 0
  let newLine = 0
  let inHunk = false
  let start = 0
  let count = 0
  let chars = 0
  while (start < patch.length) {
    if (!active()) return null
    const end = patch.indexOf('\n', start)
    const raw = patch.slice(start, end < 0 ? patch.length : end)
    start = end < 0 ? patch.length : end + 1
    const previous = lines.length
    if (raw.startsWith('diff --git ')) inHunk = false
    else if (raw.startsWith('@@ ')) {
      const header = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(raw)
      if (!header) return []
      oldLine = Number(header[1])
      newLine = Number(header[2])
      inHunk = true
      lines.push({ kind: 'hunk', text: raw, oldLine: null, newLine: null })
    } else if (inHunk && raw.startsWith('+')) {
      lines.push({ kind: 'add', text: raw.slice(1), oldLine: null, newLine: newLine++ })
    } else if (inHunk && raw.startsWith('-')) {
      lines.push({ kind: 'remove', text: raw.slice(1), oldLine: oldLine++, newLine: null })
    } else if (inHunk && raw.startsWith(' ')) {
      lines.push({ kind: 'context', text: raw.slice(1), oldLine: oldLine++, newLine: newLine++ })
    } else if (inHunk && raw.startsWith('\\ No newline')) {
      lines.push({ kind: 'hunk', text: raw, oldLine: null, newLine: null })
    } else if (inHunk) {
      return []
    }
    if (lines.length > previous) highlight?.(lines[previous]!)
    chars += raw.length
    if (++count % 512 === 0 || chars >= 65536) {
      chars = 0
      await new Promise<void>((resolve) => setTimeout(resolve, 0))
    }
  }
  return active() ? lines : null
}
