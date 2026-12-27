import { parse, type Element, type Node } from 'parse5'

export type HtmlScreen = {
  id: string
  name: string
  width: number
  height: number
  anchors: { id: string; label: string }[]
}

export type HtmlWireframe = {
  id: string
  name: string
  revision: string
  screens: HtmlScreen[]
  // Validation checks the format. Authored HTML still requires an isolated frame.
  untrustedSource: string
}

const excluded = new Set([
  'script',
  'iframe',
  'frame',
  'frameset',
  'object',
  'embed',
  'base',
  'link',
  'template',
])

function attribute(element: Element, name: string) {
  return element.attrs.find((attr) => attr.name === name)?.value
}

function identifier(id: string) {
  if (!/^[a-zA-Z0-9._-]{1,128}$/.test(id))
    throw new Error(
      'wireframe IDs must contain 1–128 ASCII letters, digits, dots, underscores, or hyphens',
    )
  return id
}

function dimension(element: Element, name: string, fallback: number) {
  const raw = attribute(element, name)
  if (raw === undefined) return fallback
  if (!/^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/.test(raw))
    throw new Error(`invalid ${name}: ${raw}`)
  const value = Math.fround(Number(raw))
  if (!Number.isFinite(value) || value <= 0 || value > 16384)
    throw new Error(`${name} must be finite and between 0 and 16384 pixels`)
  return value
}

function clip(text: string, length: number) {
  return Array.from(text.slice(0, length * 2))
    .slice(0, length)
    .join('')
}

// Only called after checking the full tree against the depth and node limits.
function textContent(node: Node): string {
  if ('value' in node) return node.value
  return 'childNodes' in node ? node.childNodes.map(textContent).join('') : ''
}

function metadata(head: Element[], name: string) {
  const meta = head.filter(
    (element) => element.tagName === 'meta' && attribute(element, 'name') === name,
  )
  if (meta.length !== 1) throw new Error(`expected exactly one ${name} meta element in head`)
  const value = attribute(meta[0], 'content')
  if (value === undefined) throw new Error('missing content for ' + name)
  return value
}

// Keep the same document, screen and anchor identities as waku-protocol's
// HtmlWireframe::parse. This parser has no browser, network or live DOM.
export async function parseHtmlWireframe(source: string): Promise<HtmlWireframe> {
  const bytes = new TextEncoder().encode(source)
  if (bytes.length > 1048576) throw new Error('wireframe exceeds the 1 MiB limit')
  const tree = parse(source)
  const screens: HtmlScreen[] = []
  const head: Element[] = []
  const labels: { element: Element; anchor: HtmlScreen['anchors'][number] }[] = []
  let nodes = 0

  function visit(node: Node, depth: number, screen?: HtmlScreen) {
    if (++nodes > 2000 || depth > 64)
      throw new Error('wireframe exceeds 2000 DOM nodes or 64 nesting levels')
    if ('tagName' in node) {
      const name = node.tagName.toLowerCase()
      if (excluded.has(name)) throw new Error(`HTML wireframes do not support <${name}> elements`)
      for (const attr of node.attrs) {
        const key = attr.name.toLowerCase()
        if (key.startsWith('on') || key === 'srcdoc' || key === 'http-equiv')
          throw new Error(`HTML wireframes do not support ${key} attributes`)
      }
      if (node.parentNode && 'tagName' in node.parentNode && node.parentNode.tagName === 'head')
        head.push(node)
      const id = attribute(node, 'data-wireframe-screen')
      if (id !== undefined) {
        if (screen) throw new Error('wireframe screens cannot be nested')
        identifier(id)
        if (screens.some((item) => item.id === id))
          throw new Error('duplicate wireframe screen ID: ' + id)
        if (screens.length >= 64) throw new Error('wireframe exceeds 64 screens')
        screen = {
          id,
          name: clip(attribute(node, 'aria-label') ?? id, 160),
          width: dimension(node, 'data-wireframe-width', 800),
          height: dimension(node, 'data-wireframe-height', 600),
          anchors: [],
        }
        screens.push(screen)
      }
      const anchorId = attribute(node, 'data-wireframe-id')
      if (anchorId !== undefined) {
        identifier(anchorId)
        if (!screen) throw new Error(`anchor ${anchorId} must be inside a named wireframe screen`)
        if (screen.anchors.some((item) => item.id === anchorId))
          throw new Error(`duplicate anchor ID ${anchorId} in screen ${screen.id}`)
        const anchor = { id: anchorId, label: '' }
        screen.anchors.push(anchor)
        labels.push({ element: node, anchor })
      }
    }
    if ('childNodes' in node) for (const child of node.childNodes) visit(child, depth + 1, screen)
  }
  visit(tree, 0)
  const version = metadata(head, 'goddard-wireframe-version')
  if (version !== '1') throw new Error('unsupported HTML wireframe version: ' + version)
  const id = identifier(metadata(head, 'goddard-wireframe-id'))
  if (!screens.length) throw new Error('HTML wireframes require at least one named screen')
  for (const { element, anchor } of labels) {
    const text = attribute(element, 'aria-label') ?? textContent(element)
    anchor.label = clip(text.trim().replace(/\s+/gu, ' '), 160)
  }
  const title = head
    .filter((node) => node.tagName === 'title')
    .map(textContent)
    .join('')
    .trim()
  const digest = await crypto.subtle.digest('SHA-256', bytes)
  const revision = Array.from(new Uint8Array(digest), (byte) =>
    byte.toString(16).padStart(2, '0'),
  ).join('')
  return { id, name: clip(title || id, 256), revision, screens, untrustedSource: source }
}
