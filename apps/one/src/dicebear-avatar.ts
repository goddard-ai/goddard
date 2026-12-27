// Same bundled DiceBear 11 style definitions and selection order as
// src/app/boss_moods.rs. The style metadata includes the artwork licenses.
import moods from '../../../src/app/boss_moods.json'
import gaze from '../../../src/app/boss_moods/gaze.json'
import lineFace from '../../../src/app/boss_moods/line-face.json'

type Range = { min: number; max: number; step?: number }
type Element = {
  name?: string
  type?: string
  attributes?: Record<string, string | { name: string } | undefined>
  children?: Element[]
}
type Component = {
  width: number
  height: number
  probability?: number
  translate?: { x?: Range; y?: Range }
  rotate?: Range
  scale?: Range
  variants: Record<string, { weight?: number; elements: Element[] }>
}
type Style = {
  canvas: { width: number; height: number; elements: Element[] }
  components: Record<string, Component>
  colors: Record<string, { values: string[]; contrastTo?: string }>
}
const styles: Record<'diceBear' | 'gaze' | 'lineFace', Style> = { diceBear: moods, gaze, lineFace }

function generator(seed: string, key: string) {
  const input = seed + ':' + key
  let hash = 0x811c9dc5
  for (let i = 0; i < input.length; i++) hash = Math.imul(hash ^ input.charCodeAt(i), 0x01000193)
  return () => {
    hash = (hash + 0x6d2b79f5) | 0
    let t = Math.imul(hash ^ (hash >>> 15), hash | 1)
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61)
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

function luminance(hex: string) {
  if (!/^#(?:[\da-f]{3}|[\da-f]{6}|[\da-f]{8})$/i.test(hex)) return 0
  function channel(i: number) {
    const s =
      parseInt(hex.length === 4 ? hex[i]!.repeat(2) : hex.slice(i * 2 - 1, i * 2 + 1), 16) / 255
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
  }
  return 0.2126 * channel(1) + 0.7152 * channel(2) + 0.0722 * channel(3)
}

function palette(style: Style, seed: string) {
  const colors = new Map<string, string>()
  function pick(name: string): string {
    const known = colors.get(name)
    if (known) return known
    const pool = style.colors[name]
    if (!pool?.values.length) return '#1e293b'
    let selected: string
    if (pool.contrastTo) {
      const reference = luminance(pick(pool.contrastTo)) + 0.05
      const contrast = (hex: string) => {
        const ratio = (luminance(hex) + 0.05) / reference
        return Math.max(ratio, 1 / ratio)
      }
      selected = pool.values.reduce((best, next) => (contrast(next) > contrast(best) ? next : best))
    } else {
      const random = generator(seed, name + 'Color')
      const values = [...new Set(pool.values)].sort()
      for (let i = values.length - 1; i > 0; i--) {
        const j = Math.floor(random() * (i + 1))
        const previous = values[i]!
        values[i] = values[j]!
        values[j] = previous
      }
      selected = values[0]!
    }
    colors.set(name, selected)
    return selected
  }
  return pick
}

function num(value: number) {
  return String(Math.floor(value * 100000 + 0.5) / 100000)
}

function choose(seed: string, name: string, component: Component) {
  const draw = (key: string) => generator(seed, name + key)()
  if (draw('Probability') * 100 >= (component.probability ?? 100)) return
  const variants = Object.keys(component.variants)
    .sort()
    .map((key) => component.variants[key]!)
  const total = variants.reduce((sum, v) => sum + (v.weight ?? 1), 0)
  const roll = draw('Variant')
  let cumulative = 0
  const variant =
    total <= 0
      ? variants[Math.floor(roll * variants.length)]
      : (variants.find((v) => (cumulative += v.weight ?? 1) > roll * total) ?? variants.at(-1))
  if (!variant) return

  function sample(key: string, range?: Range, fallback = 0) {
    if (!range) return fallback
    const min = Math.min(range.min, range.max),
      max = Math.max(range.min, range.max)
    const step = range.step ?? 0
    const value =
      step > 0
        ? min + Math.floor(draw(key) * (Math.floor((max - min) / step) + 1)) * step
        : min + draw(key) * (max - min)
    return Math.floor(value * 10000 + 0.5) / 10000
  }
  const x = (sample('TranslateX', component.translate?.x) * component.width) / 100
  const y = (sample('TranslateY', component.translate?.y) * component.height) / 100
  const angle = sample('Rotate', component.rotate)
  const scale = sample('Scale', component.scale, 1)
  const cx = component.width / 2,
    cy = component.height / 2
  const parts: string[] = []
  if (x || y) parts.push('translate(' + num(x) + ', ' + num(y) + ')')
  if (angle) parts.push('rotate(' + [angle, cx, cy].map(num).join(', ') + ')')
  if (scale !== 1)
    parts.push(
      'translate(' +
        num(cx) +
        ', ' +
        num(cy) +
        ') scale(' +
        num(scale) +
        ') translate(' +
        num(-cx) +
        ', ' +
        num(-cy) +
        ')',
    )
  return { elements: variant.elements, transform: parts.join(' ') }
}

function attribute(key: string, value: string) {
  return (
    ' ' +
    key +
    '="' +
    value.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('"', '&quot;') +
    '"'
  )
}

export function dicebearAvatar(kind: keyof typeof styles, seed: string) {
  const style = styles[kind]
  const color = palette(style, seed)
  const defs: string[] = []
  const picks = new Map<string, ReturnType<typeof choose>>()
  function render(element: Element): string {
    const { name, attributes = {}, children = [] } = element
    if (!name) return ''
    const component = element.type === 'component'
    let transform = ''
    let body = ''
    if (component) {
      const spec = style.components[name]
      if (!spec) return ''
      if (!picks.has(name)) {
        const pick = choose(seed, name, spec)
        picks.set(name, pick)
        if (pick) {
          const content = pick.elements.map(render).join('')
          defs.push('<g id="' + name + '">' + content + '</g>')
        }
      }
      const pick = picks.get(name)
      if (!pick) return ''
      transform = [attributes.transform, pick.transform].filter(Boolean).join(' ')
    } else if (name === 'defs') {
      for (const child of children) {
        const def = render(child)
        if (def) defs.push(def)
      }
      return ''
    } else {
      body = children.map(render).join('')
      if (!body && children.length && !attributes.id) return ''
    }
    let attrs = ''
    for (const key of Object.keys(attributes).sort()) {
      const value = attributes[key]!
      attrs += attribute(
        key,
        component && key === 'transform'
          ? transform
          : typeof value === 'string'
            ? value
            : color(value.name),
      )
    }
    if (component) {
      if (transform && !('transform' in attributes)) attrs += attribute('transform', transform)
      return '<use' + attrs + ' href="#' + name + '"></use>'
    }
    return '<' + name + attrs + (body ? '>' + body + '</' + name + '>' : '/>')
  }
  const { width, height, elements } = style.canvas
  const body = elements.map(render).join('')
  const clip =
    kind === 'lineFace'
      ? '<circle cx="' +
        num(width / 2) +
        '" cy="' +
        num(height / 2) +
        '" r="' +
        num(Math.min(width, height) / 2) +
        '"/>'
      : '<rect width="' + num(width) + '" height="' + num(height) + '" rx="0" ry="0"/>'
  return (
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ' +
    num(width) +
    ' ' +
    num(height) +
    '" fill="none" shape-rendering="auto" width="256" height="256"><defs>' +
    defs.join('') +
    '<clipPath id="clip">' +
    clip +
    '</clipPath></defs><g clip-path="url(#clip)">' +
    body +
    '</g></svg>'
  )
}
