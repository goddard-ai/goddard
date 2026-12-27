import type { CSSProperties as ReactStyle } from 'react'
import type { WireNode, WireScreen } from './wireframe'

type CSSProperties = ReactStyle & { [property: `--${string}`]: string | number | undefined }

export function fitScreen(screen: WireScreen, available: number) {
  const scale = Math.min(1, Math.max(0, available) / screen.width)
  return { scale, width: screen.width * scale, height: screen.height * scale }
}

const fills = {
  surface: 'raised',
  inset: 'inset, var(--canvas)',
  overlay: 'overlay, var(--selected)',
  ink: 'text',
  accent: 'accent',
}
const lines = {
  surface: 'line, var(--hairline)',
  inset: 'line, var(--hairline)',
  overlay: 'border-strong, var(--text-secondary)',
  ink: 'border-strong, var(--text-secondary)',
  accent: 'accent',
}
const tones = {
  primary: 'text',
  secondary: 'text-secondary',
  tertiary: 'text-tertiary',
  accent: 'accent',
}
const fonts = { title: [16, 600], body: [13, 400], caption: [11, 400], label: [12, 500] }
const align = {
  start: 'flex-start',
  end: 'flex-end',
  center: 'center',
  stretch: 'stretch',
  space_between: 'space-between',
}

export function wireNodeStyle(
  node: WireNode,
  parent: 'row' | 'column' | null,
  scale: number,
): CSSProperties {
  const row = parent === 'row'
  if (node.type === 'divider')
    return {
      flex: 'none',
      background: 'var(--hairline)',
      width: row ? scale : '100%',
      height: row ? '100%' : scale,
    }
  const style: CSSProperties = {}
  if (!parent) {
    style.width = '100%'
    style.height = '100%'
  } else {
    if (typeof node.width === 'number') style.width = node.width * scale
    else if (node.width === 'fill') {
      if (row) {
        style.flex = 1
        style.minWidth = 0
      } else style.width = '100%'
    }
    if (typeof node.height === 'number') style.height = node.height * scale
    else if (node.height === 'fill') {
      if (!row) {
        style.flex = 1
        style.minHeight = 0
      } else style.height = '100%'
    }
  }
  if (node.type === 'text') {
    const [size, weight] = fonts[node.role]
    style.fontSize = `calc(${size * scale}px * var(--ui-font-scale, 1))`
    style.fontWeight = weight
    style.textAlign = node.align === 'start' ? 'left' : node.align === 'end' ? 'right' : 'center'
    style.color = `var(--${tones[node.tone]})`
    return style
  }
  if (node.fill) style.background = `var(--${fills[node.fill]})`
  if (node.stroke) style.border = `${scale}px solid var(--${lines[node.stroke]})`
  if (node.cornerRadius > 0) style.borderRadius = node.cornerRadius * scale
  if (node.type === 'rect') {
    style.color =
      node.fill === 'ink' || node.fill === 'accent' ? 'var(--on-inverse)' : 'var(--text-tertiary)'
    style.fontSize = `calc(${12 * scale}px * var(--ui-font-scale, 1))`
  } else {
    style.display = 'flex'
    style.flexDirection = node.direction
    style.gap = node.gap * scale
    style.padding = `${node.padding.y * scale}px ${node.padding.x * scale}px`
    style.alignItems = align[node.align]
    style.justifyContent = align[node.justify]
  }
  return style
}

export function scrollWireframe(
  view: Pick<HTMLElement, 'scrollLeft' | 'scrollTop' | 'scrollHeight'>,
  key: string,
) {
  switch (key) {
    case 'ArrowLeft':
      view.scrollLeft -= 40
      break
    case 'ArrowRight':
      view.scrollLeft += 40
      break
    case 'ArrowUp':
      view.scrollTop -= 40
      break
    case 'ArrowDown':
      view.scrollTop += 40
      break
    case 'PageUp':
      view.scrollTop -= 400
      break
    case 'PageDown':
      view.scrollTop += 400
      break
    case 'Home':
      view.scrollTop = view.scrollLeft = 0
      break
    case 'End':
      view.scrollTop = view.scrollHeight
      break
    default:
      return false
  }
  return true
}
