import { desktopText, type DesktopLocale } from './desktop-language'
import type { ActivityFileChange } from '@waku/client'
import { diffHighlighter, type SyntaxToken } from './diff-highlight'
export type DiffLineKind = 'hunk' | 'add' | 'remove' | 'context' | 'gap'

export interface DiffLine {
  kind: DiffLineKind
  text: string
  oldLine: number | null
  newLine: number | null
  hiddenLines?: number
  tokens?: SyntaxToken[]
}

const MAX_DIFF_LINES = 400
const MAX_PARSED_LINES = 50_000
const DEFAULT_CONTEXT_LINES = 3

function* diffLines(diff: string): Generator<string> {
  let start = 0
  while (start <= diff.length) {
    const end = diff.indexOf('\n', start)
    if (end < 0) {
      yield diff.slice(start)
      return
    }
    yield diff.slice(start, end)
    start = end + 1
  }
}

interface ParseUnifiedDiffOptions {
  syntaxPath?: string
  activityLimit?: number
  /** Collapse unchanged runs while retaining this many rows beside changes. */
  contextLines?: number
  /** Positioned hunk headers are redundant when numbered rows are shown. */
  hidePositionedHunks?: boolean
}

/**
 * Parses the normalized unified diff carried on ActivityFileChange.diff.
 * File headers are dropped (the surrounding UI already names the file) and
 * hunk headers may be a bare `@@` when the provider never reported positions.
 */
export function parseUnifiedDiff(diff: string, options: ParseUnifiedDiffOptions = {}) {
  const activity = options.activityLimit !== undefined
  const parsed: DiffLine[] = []
  const boundaries = options.syntaxPath ? new Set<number>() : undefined
  const compact = options.contextLines !== undefined
  let oldLine: number | null = null
  let newLine: number | null = null
  let previousOldNext = 1
  let previousNewNext = 1
  let scanned = 0
  let capped = false

  for (const raw of diffLines(diff)) {
    if (scanned++ >= MAX_PARSED_LINES) {
      capped = true
      break
    }
    if (raw.startsWith('diff --git')) {
      oldLine = null
      newLine = null
      previousOldNext = 1
      previousNewNext = 1
      continue
    }
    if (activity && !raw) continue
    if (
      raw.startsWith('index ') ||
      raw.startsWith('--- ') ||
      raw.startsWith('+++ ') ||
      (!activity && (raw === '---' || raw === '+++' || raw.startsWith('\\ No newline')))
    ) {
      continue
    }
    if (raw.startsWith('@@')) {
      boundaries?.add(parsed.length)
      const starts = parseHunkStarts(raw)
      if (starts) {
        if (compact || activity) {
          const hidden = Math.max(
            starts.oldLine - previousOldNext,
            starts.newLine - previousNewNext,
          )
          if (hidden > 0) appendGap(parsed, hidden)
          else if (activity && (previousOldNext !== 1 || previousNewNext !== 1))
            parsed.push({ kind: 'hunk', text: raw, oldLine: null, newLine: null })
        }
        oldLine = starts.oldLine
        newLine = starts.newLine
        if (!activity && !options.hidePositionedHunks) {
          parsed.push({
            kind: 'hunk',
            text: raw.trim(),
            oldLine: null,
            newLine: null,
          })
        }
      } else {
        oldLine = null
        newLine = null
        if (!activity || parsed.length)
          parsed.push({
            kind: 'hunk',
            text: activity ? '' : raw.trim(),
            oldLine: null,
            newLine: null,
          })
      }
      continue
    }
    if (raw.startsWith('+')) {
      parsed.push({ kind: 'add', text: raw.slice(1), oldLine: null, newLine })
      if (newLine !== null) {
        newLine += 1
        previousNewNext = newLine
      }
      continue
    }
    if (raw.startsWith('-')) {
      parsed.push({ kind: 'remove', text: raw.slice(1), oldLine, newLine: null })
      if (oldLine !== null) {
        oldLine += 1
        previousOldNext = oldLine
      }
      continue
    }
    if (activity && !raw.startsWith(' ')) {
      if (raw.startsWith('\\'))
        parsed.push({ kind: 'hunk', text: raw.slice(1), oldLine: null, newLine: null })
      continue
    }
    parsed.push({
      kind: 'context',
      text: raw.startsWith(' ') ? raw.slice(1) : raw,
      oldLine,
      newLine,
    })
    if (oldLine !== null) {
      oldLine += 1
      previousOldNext = oldLine
    }
    if (newLine !== null) {
      newLine += 1
      previousNewNext = newLine
    }
  }

  while (
    !activity &&
    parsed.length &&
    parsed.at(-1)!.text === '' &&
    parsed.at(-1)!.kind === 'context'
  ) {
    parsed.pop()
  }

  const presented = compact
    ? collapseContext(parsed, Math.max(0, options.contextLines ?? DEFAULT_CONTEXT_LINES))
    : parsed
  const lines = presented.slice(0, options.activityLimit ?? MAX_DIFF_LINES)
  // Activity parsing runs synchronously. Limit lexical work while retaining
  // comment and string state through collapsed context before visible edits.
  if (boundaries && options.syntaxPath) {
    const visible = new Set(lines)
    const highlight = diffHighlighter(options.syntaxPath)
    let remaining = 65536
    for (let i = 0; highlight && i < (activity ? lines.length : parsed.length); i++) {
      const line = parsed[i]!
      remaining -= line.text.length + 1
      if (remaining < 0) break
      if (boundaries.has(i)) highlight(null)
      highlight(line, visible.has(line))
    }
  }
  return {
    lines,
    truncated: capped || presented.length > lines.length,
    total: presented.length,
    capped,
  }
}

export function diffStats(lines: DiffLine[]): { additions: number; deletions: number } {
  let additions = 0
  let deletions = 0
  for (const line of lines) {
    if (line.kind === 'add') additions += 1
    else if (line.kind === 'remove') deletions += 1
  }
  return { additions, deletions }
}

function parseHunkStarts(raw: string): { oldLine: number; newLine: number } | null {
  const match = raw.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/)
  if (!match?.[1] || !match[2]) return null
  return {
    oldLine: Number.parseInt(match[1], 10),
    newLine: Number.parseInt(match[2], 10),
  }
}

function collapseContext(lines: DiffLine[], contextLines: number): DiffLine[] {
  const changeAfter = new Array<boolean>(lines.length + 1).fill(false)
  for (let index = lines.length - 1; index >= 0; index -= 1) {
    changeAfter[index] = changeAfter[index + 1] || isChange(lines[index]!)
  }

  const collapsed: DiffLine[] = []
  let sawChange = false
  let index = 0
  while (index < lines.length) {
    const line = lines[index]!
    if (line.kind !== 'context') {
      sawChange ||= isChange(line)
      collapsed.push(line)
      index += 1
      continue
    }

    const start = index
    while (index < lines.length && lines[index]!.kind === 'context') index += 1
    const run = lines.slice(start, index)
    const hasLaterChange = changeAfter[index]!
    if (!sawChange && hasLaterChange) {
      appendCollapsedLeading(collapsed, run, contextLines)
    } else if (sawChange && !hasLaterChange) {
      appendCollapsedTrailing(collapsed, run, contextLines)
    } else if (sawChange && hasLaterChange) {
      appendCollapsedBetween(collapsed, run, contextLines)
    } else {
      collapsed.push(...run)
    }
  }
  return collapsed
}

function appendCollapsedLeading(output: DiffLine[], lines: DiffLine[], contextLines: number) {
  const kept = Math.min(contextLines, lines.length)
  const hidden = lines.length - kept
  if (hidden <= 1) {
    output.push(...lines)
    return
  }
  appendGap(output, hidden)
  output.push(...lines.slice(lines.length - kept))
}

function appendCollapsedTrailing(output: DiffLine[], lines: DiffLine[], contextLines: number) {
  const kept = Math.min(contextLines, lines.length)
  const hidden = lines.length - kept
  if (hidden <= 1) {
    output.push(...lines)
    return
  }
  output.push(...lines.slice(0, kept))
  appendGap(output, hidden)
}

function appendCollapsedBetween(output: DiffLine[], lines: DiffLine[], contextLines: number) {
  const keptStart = Math.min(contextLines, lines.length)
  const keptEnd = Math.min(contextLines, lines.length - keptStart)
  const hidden = lines.length - keptStart - keptEnd
  if (hidden <= 1) {
    output.push(...lines)
    return
  }
  output.push(...lines.slice(0, keptStart))
  appendGap(output, hidden)
  output.push(...lines.slice(lines.length - keptEnd))
}

function appendGap(lines: DiffLine[], hiddenLines: number) {
  if (hiddenLines <= 0) return
  const previous = lines.at(-1)
  if (previous?.kind === 'gap') {
    previous.hiddenLines = (previous.hiddenLines ?? 0) + hiddenLines
    return
  }
  lines.push({
    kind: 'gap',
    text: '',
    oldLine: null,
    newLine: null,
    hiddenLines,
  })
}

function isChange(line: DiffLine): boolean {
  return line.kind === 'add' || line.kind === 'remove'
}

// The provider already chose which context to send. Preserve every supplied
// row, reserving space for file headers inside the same transcript budget.
export function activityDiffRows(
  changes: readonly ActivityFileChange[],
  locale: DesktopLocale = 'en',
) {
  const inputs = changes.filter((change) => change.diff != null)
  const showHeaders = inputs.length > 1
  const files: { change: ActivityFileChange; lines: DiffLine[] }[] = []
  let total = 0
  let capped = false
  for (const change of inputs) {
    const include = total < MAX_DIFF_LINES
    if (showHeaders) total++
    const parsed = parseUnifiedDiff(change.diff!, {
      activityLimit: Math.max(0, MAX_DIFF_LINES - total),
      syntaxPath: include ? change.path : undefined,
    })
    total += parsed.total
    capped ||= parsed.capped
    if (include && (showHeaders || parsed.lines.length)) files.push({ change, lines: parsed.lines })
    if (total >= MAX_PARSED_LINES) break
  }
  const hidden = Math.max(0, Math.min(total, MAX_PARSED_LINES) - MAX_DIFF_LINES)
  const note = capped ? desktopText(locale, 'diff.omitted') : hiddenDiffNote(hidden, locale)
  return { files, showHeaders, note }
}

export function hiddenDiffNote(hidden: number, locale: DesktopLocale = 'en') {
  return hidden > 0
    ? desktopText(locale, hidden === 1 ? 'diff.rows_hidden_one' : 'diff.rows_hidden', {
        count: hidden,
      })
    : null
}
