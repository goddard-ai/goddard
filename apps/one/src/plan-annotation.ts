import { fromMarkdown } from 'mdast-util-from-markdown'
import { gfmFromMarkdown } from 'mdast-util-gfm'
import { gfm } from 'micromark-extension-gfm'
import {
  selectedFilePassage,
  type AnnotationPassage,
  type TranscriptSelection,
} from './transcript-annotation'

type Node = { type: string; value?: string; children?: Node[] }
function rendered(node: Node): string {
  if (node.type === 'html' || node.type === 'definition') return ''
  if (node.type === 'break') return '\n'
  if (node.value != null) return node.value
  const separator = ['list', 'listItem', 'blockquote', 'table', 'tableRow'].includes(node.type)
    ? '\n'
    : ''
  return node.children?.map(rendered).join(separator) ?? ''
}
const flat = (value: string) => value.replace(/\s+/g, ' ').trim()

// The native selection contains painted text. Locate it in visible Markdown
// blocks first so a URL or hidden reference definition cannot claim a quote.
export function planPassage(
  session: string,
  path: string,
  source: string,
  text: string,
  context?: string,
): AnnotationPassage | null {
  if (!session) return null
  return markdownPassage(path, source, text, context, session)
}

export function markdownPassage(
  path: string,
  source: string,
  text: string,
  context?: string,
  session?: string,
): AnnotationPassage | null {
  const quote = flat(text)
  if (!quote) return null
  const tree = fromMarkdown(source, { extensions: [gfm()], mdastExtensions: [gfmFromMarkdown()] })
  let painted = ''
  const blocks = tree.children.flatMap((node, index) => {
    const value = flat(rendered(node))
    const start = node.position?.start.offset
    const end = node.position?.end.offset
    if (!value || start == null || end == null) return []
    if (painted) painted += ' '
    const offset = painted.length
    painted += value
    return [{ index, offset, start, end }]
  })
  let at = painted.indexOf(quote)
  if (at < 0) return null
  if (painted.indexOf(quote, at + 1) >= 0) {
    const around = flat(context ?? '')
    const local = around.indexOf(quote)
    const base = painted.indexOf(around)
    if (
      local < 0 ||
      base < 0 ||
      around.lastIndexOf(quote) !== local ||
      painted.lastIndexOf(around) !== base
    )
      return null
    at = base + local
  }
  const first = blocks.findLast((block) => block.offset <= at)
  const last = blocks.findLast((block) => block.offset < at + quote.length)
  if (!first || !last) return null
  const block = source.slice(first.start, last.end)
  const offset = block.indexOf(text)
  const exact = offset >= 0 && block.lastIndexOf(text) === offset
  const start = exact ? first.start + offset : first.start
  const end = exact ? start + text.length : last.end
  const passage = selectedFilePassage(path, source, start, end)
  if (!passage?.file) return null
  return {
    messageId: passage.messageId,
    text,
    // GPUI reserves the low 16 bits for ordinals within each top-level block.
    blockIndex: first.index,
    file: {
      ...passage.file,
      ...(session ? { plan_session: session } : {}),
      ...(exact ? { source: text } : { start: 0, end: 0 }),
    },
  }
}

export function markdownSelection(selection: TranscriptSelection | null, owner: Element) {
  if (!selection || selection.isCollapsed || selection.rangeCount !== 1) return null
  const { anchorNode, focusNode } = selection
  if (!anchorNode || !focusNode || !owner.contains(anchorNode) || !owner.contains(focusNode))
    return null
  const text = selection.toString()
  if (!text.trim()) return null
  const context = anchorNode === focusNode ? (anchorNode.textContent ?? undefined) : undefined
  return { text, context }
}
