import { markdownHeadingLine, splitFilePosition } from './file-position'
import { markdownSplitContext } from './transcript-code-blocks'
import { transcriptTaskLink } from './transcript-task-link'

export type PlanLocation = { heading: string } | { line: number }

// Boss file paths are relative to the daemon's files root, including on remote hosts.
// Decode before walking components so encoded separators cannot bypass the root.
export function planLink(source: string, target: string) {
  const raw = target.trim()
  const task = transcriptTaskLink(raw)
  if (task?.taskId) return { kind: 'task' as const, task }
  if (/^(?:https?:\/\/|mailto:)/i.test(raw)) return { kind: 'external' as const, url: raw }
  let path: string
  let location: PlanLocation | undefined
  try {
    const hash = raw.indexOf('#')
    const fragment = hash < 0 ? '' : decodeURIComponent(raw.slice(hash + 1))
    const file = splitFilePosition(decodeURIComponent(raw.split(/[?#]/, 1)[0]!))
    path = file.path
    const match = /^L([1-9]\d*)(?:C[1-9]\d*)?$/.exec(fragment)
    const line = match ? Number(match[1]) : file.line
    if (line && Number.isSafeInteger(line)) location = { line }
    else if (fragment) location = { heading: fragment }
    if (!path && raw.startsWith('#') && location)
      return { kind: 'file' as const, path: source, location }
  } catch {
    return null
  }
  if (path.startsWith('/') || /[:\\\0]/.test(path) || !/\.(md|mdx|markdown|mdown)$/i.test(path))
    return null
  const parts = source.split('/').slice(0, -1)
  for (const part of path.split('/')) {
    if (!part || part === '.') continue
    if (part === '..') {
      if (!parts.length) return null
      parts.pop()
    } else parts.push(part)
  }
  const resolved = parts.join('/').replace(/^memory\/plans\//, 'plans/')
  if (resolved === source && !location) return null
  return { kind: 'file' as const, path: resolved, location }
}

// Only split at a top-level block, never inside a list, quote or code fence.
export function planLanding(source: string, location?: PlanLocation) {
  if (!location) return null
  const line = 'line' in location ? location.line : markdownHeadingLine(source, location.heading)
  if (!line) return null
  const context = markdownSplitContext(source)
  if (!context) return null
  const target = context.tree.children.find(
    (node) => node.type !== 'definition' && node.position && node.position.end.line >= line,
  )
  const offset = target?.position?.start.offset
  if (offset == null) return null
  return {
    before: offset ? context.referencePrefix + source.slice(0, offset) : '',
    after: offset ? context.referencePrefix + source.slice(offset) : source,
  }
}
