import { parseMarkdown } from './transcript-code-blocks'
import { reasoningStart } from './activity-viewport'

const limit = 48
export type ReasoningPreview = { start: number; window: string; source: string }

export function reasoningPreview(content: string, previous?: ReasoningPreview): ReasoningPreview {
  const start = reasoningStart(content, previous?.start ?? 0)
  const window = content.slice(start)
  if (previous && previous.start === start && window.startsWith(previous.window)) {
    const delta = window.slice(previous.window.length)
    // Appending prose to a plain final line can't introduce another top-level block.
    if (!delta || (!/[\r\n]/.test(delta) && /(?:^|\n)[a-zA-Z][^\r\n]*$/.test(previous.window))) {
      return { start, window, source: previous.source + delta }
    }
  }
  return { start, window, source: markdownTail(window) }
}

function markdownTail(source: string) {
  // A new top-level block needs a new nonblank line. Keep source offsets
  // rather than joining lines so CRLF and indentation survive the cut.
  let count = 0
  let paragraphs = true
  let list = true
  const starts: number[] = []
  let blank = true
  for (const match of source.matchAll(/([^\r\n]*)(?:\r\n?|\n|$)/g)) {
    const line = match[1]!
    if (/^[ \t]*$/.test(line)) {
      blank = true
      continue
    }
    count++
    if (!/^[a-zA-Z]/.test(line)) paragraphs = false
    if (!/^- [a-zA-Z]/.test(line)) list = false
    if (blank) starts.push(match.index)
    blank = false
  }
  if (count <= limit || list) return source
  if (paragraphs) {
    return starts.length <= limit ? source : source.slice(starts.at(-limit))
  }

  // Keep lists, fenced code, tables and blockquotes intact. References
  // resolve across blocks, including definitions inside a discarded quote.
  const tree = parseMarkdown(source)
  const blocks = tree.children.filter(
    (node) => node.type !== 'definition' && node.type !== 'footnoteDefinition',
  )
  if (blocks.length <= limit) return source
  const first = blocks.at(-limit)?.position?.start
  if (first?.offset == null) return source
  const offset = first.offset - first.column + 1
  const definitions: string[] = []
  function collect(node: (typeof tree.children)[number]) {
    const from = node.position?.start.offset
    if (from == null || from >= offset) return
    if (node.type === 'definition' || node.type === 'footnoteDefinition') {
      const to = node.position?.end.offset
      if (to != null) definitions.push(source.slice(from, to))
    } else if ('children' in node) {
      for (const child of node.children) collect(child)
    }
  }
  for (const child of tree.children) collect(child)
  return [...definitions, source.slice(offset)].join('\n\n')
}
