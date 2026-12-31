import { atomVisibleText, type Message } from '@waku/client'
import { fromMarkdown } from 'mdast-util-from-markdown'
import { gfmFromMarkdown } from 'mdast-util-gfm'
import { gfm } from 'micromark-extension-gfm'

export type SentPaste = { messageId: string; index: number; text: string }
export const sentPasteScheme = 'goddard-paste:'

// Keep the text used for copy, search, and bubble sizing separate from the
// Markdown link projection. Payloads never enter a URL or Markdown source.
export function sentPasteLinks(messageId: string, source: string, atoms: Message['atoms']) {
  if (!atoms?.length || !source.includes('\uFFF9') || source.includes(sentPasteScheme)) return
  const tree = fromMarkdown(source, { extensions: [gfm()], mdastExtensions: [gfmFromMarkdown()] })
  const prose: { start: number; end: number }[] = []
  type Node = { type: string; position?: typeof tree.position; children?: readonly Node[] }
  function visit(node: Node) {
    if (node.type === 'link' || node.type === 'linkReference') return
    if (node.type === 'text' && node.position) {
      const { start, end } = node.position
      if (start.offset != null && end.offset != null)
        prose.push({ start: start.offset, end: end.offset })
    } else node.children?.forEach(visit)
  }
  visit(tree)
  const targets = new Map<string, SentPaste>()
  let index = 0
  let range = 0
  const markdown = source.replace(
    /\uFFF9([^\uFFFA]*)\uFFFA/g,
    (span, body: string, offset: number) => {
      const atomIndex = index++
      const atom = atoms[atomIndex]
      const label = atomVisibleText(span)
      while (range < prose.length && prose[range].end <= offset) range++
      if (
        !atom ||
        atom.session_id ||
        body.startsWith('\uFFFB') ||
        /^[\uFE00-\uFE0F]{32}/.test(body) ||
        !label ||
        label !== atom.label ||
        /[\r\n]/.test(label) ||
        !prose[range] ||
        prose[range].start > offset ||
        prose[range].end < offset + span.length
      )
        return label
      const target = sentPasteScheme + atomIndex
      targets.set(target, { messageId, index: atomIndex, text: atom.payload })
      return '[' + label.replace(/[\\[\]*_`<>~]/g, '\\$&') + '](' + target + ')'
    },
  )
  if (targets.size) return { markdown: atomVisibleText(markdown), targets }
}
