// Mirrors crates/waku-protocol/src/wireframe.rs. Only decoded fields reach the renderer.
type Size = number | 'fill' | 'hug'
type Tone = 'surface' | 'inset' | 'overlay' | 'ink' | 'accent'
type Bounds = { width: Size; height: Size }
type Surface = Bounds & { fill?: Tone; stroke?: Tone; cornerRadius: number }

export type WireNode = { annotations?: string } & (
  | { type: 'divider' }
  | (Surface & { type: 'rect'; label?: string })
  | (Bounds & {
      type: 'text'
      text: string
      role: 'body' | 'title' | 'caption' | 'label'
      tone: 'primary' | 'secondary' | 'tertiary' | 'accent'
      align: 'start' | 'center' | 'end'
    })
  | (Surface & {
      type: 'frame'
      direction: 'column' | 'row'
      gap: number
      padding: { x: number; y: number }
      align: 'stretch' | 'start' | 'center' | 'end'
      justify: 'start' | 'center' | 'end' | 'space_between'
      children: WireNode[]
    })
)
export type WireScreen = { name: string; width: number; height: number; root: WireNode }
export type Wireframe = { version: 1; name: string; screens: WireScreen[] }

function malformed(reason: string): never {
  throw new Error('malformed wireframe document: ' + reason)
}

function object(value: unknown) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) malformed('expected an object')
  return value as Record<string, unknown>
}

function list(value: unknown = []): unknown[] {
  if (!Array.isArray(value)) malformed('expected an array')
  return value
}

function text(value: unknown) {
  if (typeof value !== 'string') malformed('expected a string')
  return value
}

function pixels(value: unknown) {
  if (typeof value !== 'number' || !Number.isFinite(Math.fround(value)))
    malformed('expected a finite pixel size')
  return Math.fround(value)
}

function size(value: unknown = 'hug'): Size {
  return value === 'fill' || value === 'hug' ? value : pixels(value)
}

function choice<const T extends string>(value: unknown, ...choices: T[]): T {
  if (value === undefined) return choices[0]
  for (const option of choices) if (value === option) return option
  malformed('expected one of ' + choices.join(', '))
}

function tone(value: unknown) {
  return value == null ? undefined : choice(value, 'surface', 'inset', 'overlay', 'ink', 'accent')
}

function padding(value: unknown = 0) {
  if (typeof value === 'number') return { x: pixels(value), y: pixels(value) }
  const axes = object(value)
  return {
    x: axes.x === undefined ? 0 : pixels(axes.x),
    y: axes.y === undefined ? 0 : pixels(axes.y),
  }
}

export function parseWireframe(source: string): Wireframe {
  let raw: unknown
  try {
    raw = JSON.parse(source)
  } catch (error) {
    malformed(error instanceof Error ? error.message : 'invalid JSON')
  }
  const doc = object(raw)
  if (doc.version == null) malformed('missing required `version`')
  if (typeof doc.version !== 'number' || !Number.isInteger(doc.version) || doc.version < 0)
    malformed('`version` must be a positive integer')
  if (doc.version !== 1)
    throw new Error(`unsupported wireframe version ${doc.version} — this build reads version 1`)

  let nodes = 0
  function node(input: unknown, depth: number): WireNode {
    if (++nodes > 2000)
      throw new Error('wireframe document has 2001 nodes, over the 2000-node limit')
    // Each frame adds both an object and an array to serde_json's nesting budget.
    if (depth > 62) malformed('recursion limit exceeded')
    const item = object(input)
    const annotations = item.annotations == null ? undefined : text(item.annotations)
    if (item.type === 'divider') return { type: 'divider', annotations }
    const bounds = { width: size(item.width), height: size(item.height), annotations }
    if (item.type === 'text')
      return {
        ...bounds,
        type: 'text',
        text: text(item.text),
        role: choice(item.role, 'body', 'title', 'caption', 'label'),
        tone: choice(item.tone, 'primary', 'secondary', 'tertiary', 'accent'),
        align: choice(item.align, 'start', 'center', 'end'),
      }
    const surface = {
      ...bounds,
      fill: tone(item.fill),
      stroke: tone(item.stroke),
      cornerRadius: item.cornerRadius === undefined ? 0 : pixels(item.cornerRadius),
    }
    if (item.type === 'rect')
      return {
        ...surface,
        type: 'rect',
        label: item.label == null ? undefined : text(item.label),
      }
    if (item.type !== 'frame') malformed('expected a frame, rect, text or divider')
    return {
      ...surface,
      type: 'frame',
      direction: choice(item.direction, 'column', 'row'),
      align: choice(item.align, 'stretch', 'start', 'center', 'end'),
      justify: choice(item.justify, 'start', 'center', 'end', 'space_between'),
      padding: padding(item.padding),
      gap: item.gap === undefined ? 0 : pixels(item.gap),
      children: list(item.children).map((child) => node(child, depth + 1)),
    }
  }
  return {
    version: 1,
    name: text(doc.name),
    screens: list(doc.screens).map((input) => {
      const screen = object(input)
      const name = text(screen.name)
      const width = pixels(screen.width)
      const height = pixels(screen.height)
      if (width <= 0 || height <= 0)
        throw new Error(`wireframe screen "${name}" has invalid dimensions ${width}×${height}`)
      return { name, width, height, root: node(screen.root, 1) }
    }),
  }
}
