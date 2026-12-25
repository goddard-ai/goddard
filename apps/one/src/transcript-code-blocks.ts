import { fromMarkdown } from 'mdast-util-from-markdown'
import { gfmFromMarkdown } from 'mdast-util-gfm'
import { gfm } from 'micromark-extension-gfm'

type MarkdownPart = {
  offset: number
  source: string
  referencePrefix?: string
  code?: { language: string; text: string }
}

type MarkdownNode = { type: string; children?: readonly MarkdownNode[] }

function hasScopedDefinitions(node: MarkdownNode): boolean {
  return node.type === 'footnoteDefinition' ||
    (node.children?.some((child) => child.type === 'definition' || hasScopedDefinitions(child)) ?? false)
}

/** Isolate complete top-level fences without splitting lists, quotes, or reference scopes. */
export function transcriptCodeBlocks(source: string): MarkdownPart[] {
  if (!source.includes('```') && !source.includes('~~~')) return [{ offset: 0, source }]
  const tree = fromMarkdown(source, { extensions: [gfm()], mdastExtensions: [gfmFromMarkdown()] })
  // A footnote's numbering and backlinks depend on the whole document.
  if (tree.children.some(hasScopedDefinitions)) return [{ offset: 0, source }]
  const definitions = tree.children.flatMap((node) => {
    if (node.type !== 'definition') return []
    const start = node.position?.start.offset
    const end = node.position?.end.offset
    return start == null || end == null ? [] : [source.slice(start, end)]
  })
  const parts: MarkdownPart[] = []
  let cursor = 0
  for (const node of tree.children) {
    if (node.type !== 'code') continue
    const offset = node.position?.start.offset
    const end = node.position?.end.offset
    if (offset == null || end == null) continue
    const block = source.slice(offset, end)
    const opening = block.match(/^(`{3,}|~{3,})/)
    const lastLine = block.slice(block.lastIndexOf('\n') + 1)
    if (!opening || !block.includes('\n') ||
        !new RegExp(`^ {0,3}${opening[1]![0]}{${opening[1]!.length},}[ \t]*$`).test(lastLine))
      continue
    if (offset > cursor) parts.push({ offset: cursor, source: source.slice(cursor, offset) })
    parts.push({ offset, source: block, code: { language: node.lang ?? '', text: node.value } })
    cursor = end
  }
  if (!parts.length) return [{ offset: 0, source }]
  if (cursor < source.length) parts.push({ offset: cursor, source: source.slice(cursor) })
  if (!definitions.length) return parts
  // Keep the original order ahead of each fragment so the first definition
  // still wins when a later fragment contains a duplicate label.
  const referencePrefix = definitions.join('\n\n') + '\n\n'
  return parts.map((part) => part.code ? part : { ...part, referencePrefix })
}
