import { parseMarkdown } from './transcript-code-blocks'

type Root = ReturnType<typeof parseMarkdown>
type Node =
  | Root
  | Root['children'][number]
  | Extract<Root['children'][number], { type: 'paragraph' }>['children'][number]

const segmenter =
  typeof Intl !== 'undefined' && typeof Intl.Segmenter === 'function'
    ? new Intl.Segmenter(undefined, { granularity: 'grapheme' })
    : null
const letter = /^(?=\p{Alphabetic})[\p{Script=Latin}\p{Script=Greek}\p{Script=Cyrillic}]/u

function clusters(value: string) {
  if (/^[\x00-\x7f]*$/.test(value)) return value.split('')
  if (segmenter) return Array.from(segmenter.segment(value), (part) => part.segment)
  return value.match(/\P{Mark}\p{Mark}*|\p{Mark}+/gu) ?? []
}

// Compare the rendered structure, ignoring positions and only the strong runs
// added here. CommonMark delimiter pairing can reach across inline boundaries.
function structure(root: Root, inserted?: Map<number, number>) {
  return JSON.stringify(root, (key, value) => {
    if (key === 'position') return undefined
    if (key !== 'children') return value
    const result: unknown[] = []
    for (const child of value) {
      const prefix =
        child.type === 'strong' &&
        inserted?.has(child.position.start.offset) &&
        inserted.get(child.position.start.offset) === child.position.end.offset &&
        child.children.length === 1 &&
        child.children[0].type === 'text'
      const text = prefix ? child.children[0].value : child.type === 'text' ? child.value : undefined
      if (text === undefined) result.push(child)
      else if (typeof result.at(-1) === 'string') result[result.length - 1] += text
      else result.push(text)
    }
    return result
  })
}

export function guidedProse(source: string, fixation: number, saccade: number) {
  if (!source.trim()) return source
  const parts: string[] = []
  const inserted = new Map<number, number>()
  let cursor = 0
  let distance = saccade
  function run(value: string, start?: number) {
    const chars = clusters(value)
    if (start === undefined) {
      distance += chars.length
      return
    }
    let offset = start
    for (let i = 0; i < chars.length;) {
      const begin = i
      const from = offset
      while (i < chars.length && letter.test(chars[i]!)) offset += chars[i++]!.length
      if (i === begin) {
        distance++
        offset += chars[i++]!.length
        continue
      }
      const size = i - begin
      distance += size
      if (distance < saccade) continue
      distance = 0
      const count = Math.ceil((size * (fixation + 1)) / 10)
      const prefix = chars.slice(begin, begin + count).join('')
      const opening = from + 4 * inserted.size
      inserted.set(opening, opening + prefix.length + 4)
      parts.push(source.slice(cursor, from), '**', prefix, '**')
      cursor = from + prefix.length
    }
  }
  // TeX can span several Markdown nodes, including underscores parsed as emphasis.
  const math = Array.from(
    source.matchAll(/\$\$[\s\S]*?\$\$|\$[^$\n]+\$|\\\([\s\S]*?\\\)|\\\[[\s\S]*?\\\]/g),
    (match) => ({ start: match.index!, end: match.index! + match[0].length }),
  )
  let span = 0
  function visit(node: Node, protectedRun = false) {
    if (node.type === 'paragraph' || node.type === 'tableCell') distance = saccade
    if (node.type === 'inlineCode') return run(node.value)
    if (node.type === 'break') {
      distance++
      return
    }
    const start = node.position?.start.offset
    const end = node.position?.end.offset
    if (node.type === 'text') {
      const text = node.value
      if (protectedRun || start === undefined || source.slice(start, end) !== text) return run(text)
      let at = 0
      while (span < math.length && math[span]!.end <= start) span++
      for (let i = span; i < math.length && math[i]!.start < start + text.length; i++) {
        const range = math[i]!
        const left = Math.max(0, range.start - start)
        run(text.slice(at, left), start + at)
        at = Math.min(text.length, range.end - start)
        run(text.slice(left, at))
      }
      run(text.slice(at), start + at)
      return
    }
    if (!('children' in node) || node.type === 'heading') return
    const protect =
      protectedRun ||
      node.type === 'strong' ||
      (node.type === 'link' && source[start!] !== '[') ||
      (node.type === 'linkReference' && node.referenceType !== 'full') ||
      node.children.some((child) => child.type === 'html')
    for (const child of node.children) visit(child, protect)
  }
  try {
    // Avoid reparsing unformatted replies as Markdown on every streaming update.
    if (/^ {0,3}\p{Letter}[\p{Letter}\p{Mark}\d ,?!;'-]*\.?$/u.test(source)) {
      run(source, 0)
      return parts.length ? parts.join('') + source.slice(cursor) : source
    }
    const root = parseMarkdown(source)
    visit(root)
    if (!parts.length) return source
    const output = parts.join('') + source.slice(cursor)
    return structure(root) === structure(parseMarkdown(output), inserted) ? output : source
  } catch {
    // An incomplete or unusually deeply nested reply must remain readable.
    return source
  }
}
