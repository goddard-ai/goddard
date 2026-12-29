import { parseMarkdown } from './transcript-code-blocks'

type Node = {
  type: string
  children?: readonly Node[]
  position?: { start: { offset?: number }; end: { offset?: number } }
  identifier?: string
  url?: string
  alt?: string | null
}

function visit(node: Node, apply: (node: Node, parent?: Node) => void, parent?: Node) {
  apply(node, parent)
  for (const child of node.children ?? []) visit(child, apply, node)
}

export function githubMediaUrl(source: string) {
  if (!/^https:\/\//i.test(source) || /[\s"\\\x00-\x1f]/.test(source)) return
  try {
    const url = new URL(source)
    if (url.username || url.password || url.href.length > 8192) return
    return url.href
  } catch {
    return
  }
}

// Parse before cleaning so literal HTML in code samples stays literal. HTML
// blocks may contain an entire GitHub details fold, including multiple uploads.
export function cleanGithubBody(body: string) {
  if (!body.includes('<')) return body.replaceAll('&nbsp;', ' ').trim()
  let video = false
  let result = ''
  let offset = 0
  visit(parseMarkdown(body), (node) => {
    if (node.type !== 'html') return
    const start = node.position?.start.offset
    const end = node.position?.end.offset
    if (start == null || end == null) return
    result += body.slice(offset, start)
    offset = end
    result += body
      .slice(start, end)
      .replace(/<!--[\s\S]*?(?:-->|$)|<\/?[a-zA-Z][\w:-]*(?:"[^"]*"|'[^']*'|[^'">])*>/g, (tag) => {
        if (tag.startsWith('<!--')) return ''
        if (/^<summary\b/i.test(tag)) return '\n> **'
        if (/^<\/summary\b/i.test(tag)) return '**\n\n'
        if (/^<\/video\b/i.test(tag)) video = false
        if (!/^<(img|video|source)\b/i.test(tag)) return ''
        const opening = /^<video\b/i.test(tag)
        const clip =
          opening || (/^<source\b/i.test(tag) && (video || /\stype\s*=\s*["']video\//i.test(tag)))
        if (opening) video = !tag.endsWith('/>')
        const attrs = tag.matchAll(/\s+([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g)
        for (const [, key, double, single] of attrs) {
          if (key?.toLowerCase() !== 'src') continue
          const url = githubMediaUrl((double ?? single ?? '').trim().replaceAll('&amp;', '&'))
          if (!url) return ''
          const target = url.replaceAll('(', '%28').replaceAll(')', '%29')
          return '\n\n' + (clip ? '[video]' : '![]') + '(' + target + ')\n\n'
        }
        return ''
      })
  })
  return (result + body.slice(offset)).replaceAll('&nbsp;', ' ').trim()
}

type Part = { source: string } | { url: string; alt: string; link?: string }

export function githubBodyParts(body: string): Part[] {
  const source = cleanGithubBody(body)
  if (!source.includes('![')) return [{ source }]
  const tree = parseMarkdown(source)
  const definitions = new Map<string, string>()
  const refs: string[] = []
  visit(tree, (node) => {
    if (node.type !== 'definition' || !node.identifier || !node.url || definitions.has(node.identifier))
      return
    definitions.set(node.identifier, node.url)
    refs.push(source.slice(node.position?.start.offset, node.position?.end.offset))
  })
  const parts: Part[] = []
  let offset = 0
  let prose = ''
  function text(end: number) {
    const section = prose + source.slice(offset, end)
    prose = ''
    if (section.trim())
      parts.push({ source: refs.length ? refs.join('\n') + '\n\n' + section : section })
  }
  visit(tree, (node, parent) => {
    if (node.type !== 'image' && node.type !== 'imageReference') return
    const target = node.url ?? definitions.get(node.identifier ?? '')
    const url = target && githubMediaUrl(target)
    const linked =
      (parent?.type === 'link' || parent?.type === 'linkReference') && parent.children?.length === 1
    const block = linked && url ? parent : node
    const start = block.position?.start.offset
    const end = block.position?.end.offset
    if (start == null || end == null) return
    if (url && (linked || parent?.type === 'paragraph')) {
      text(start)
      const link = linked
        ? githubMediaUrl(parent.url ?? definitions.get(parent.identifier ?? '') ?? '')
        : undefined
      parts.push({ url, alt: node.alt ?? '', ...(link ? { link } : {}) })
    } else {
      // Never pass an unresolved image (including file: URLs inside an
      // emphasis or table) on to One's independent native image loader.
      prose += source.slice(offset, start) + (node.alt ?? '').replace(/[\\[\]*_`<>]/g, '\\$&')
    }
    offset = end
  })
  if (!offset) return [{ source }]
  text(source.length)
  return parts
}
