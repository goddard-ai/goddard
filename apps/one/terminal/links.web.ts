import { rangeFor } from './find.web'
import { ownsTerminalClick, rowLinks, terminalUri, type LinkPreferences } from './links'

declare global {
  interface Window {
    terminalConfigureLinks?: (prefs: LinkPreferences, local: boolean) => void
  }
}

// Ghostty gives each OSC 8 run a key. Styling, wide cells and the cursor
// can split a single label into multiple spans, even across a soft wrap.
function explicitLink(span: Element, encoded: string, local: boolean) {
  const [key, value] = JSON.parse(decodeURIComponent(encoded)) as [string, string]
  const target = terminalUri(value)
  if (!target || (!local && target.kind === 'file')) return
  function boundary(back: boolean) {
    let current = span
    for (let lines = 0; lines <= 100;) {
      let next = back ? current.previousElementSibling : current.nextElementSibling
      if (!next) {
        const row = current.parentElement!
        const adjacent = back ? row.previousElementSibling : row.nextElementSibling
        if (!adjacent?.matches('.term-row')) break
        next = back ? adjacent.lastElementChild : adjacent.firstElementChild
        lines++
      }
      if (next?.getAttribute('data-osc8') !== encoded) break
      current = next
    }
    return current
  }
  const first = boundary(true)
  const range = document.createRange()
  range.setStartBefore(first)
  range.setEndAfter(boundary(false))
  return {
    range,
    value,
    key,
    row: first.parentElement,
    offset: range.startOffset,
  }
}

// WTerm renders padded rows. Follow occupied final cells across soft wraps
// using the same convention as terminal search, bounded like the desktop.
function hit(container: HTMLElement, x: number, y: number, local: boolean) {
  const element = document.elementFromPoint(x, y)
  const row = element?.closest('.term-row')
  if (!row || !container.contains(row)) return
  const encoded = element?.getAttribute('data-osc8')
  if (encoded) return explicitLink(element!, encoded, local)
  const rows = [row]
  for (let i = 0; i < 100; i++) {
    const previous = rows[0]!.previousElementSibling
    if (
      !previous?.matches('.term-row') ||
      !previous.textContent ||
      previous.textContent.endsWith(' ')
    )
      break
    rows.unshift(previous)
  }
  for (let i = 0; i < 100; i++) {
    const last = rows.at(-1)!
    const next = last.nextElementSibling
    if (!next?.matches('.term-row') || !last.textContent || last.textContent.endsWith(' ')) break
    rows.push(next)
  }
  const lines = rows.map((item) => item.textContent ?? '')
  for (const link of rowLinks(lines, rows.indexOf(row), local)) {
    const { start } = link
    const range = rangeFor(rows, link)
    if (
      range &&
      Array.from(range.getClientRects()).some(
        (rect) => x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom,
      )
    )
      return {
        range,
        key: undefined,
        value: link.value,
        row: rows[start.row],
        offset: start.offset,
      }
  }
}

export function installTerminalLinks(
  container: HTMLElement,
  tracking: () => boolean,
  send: (value: unknown) => void,
) {
  let prefs: LinkPreferences | undefined
  let local = false
  let pressed: ReturnType<typeof hit>
  let position: { x: number; y: number } | undefined
  const style = document.createElement('style')
  style.textContent =
    '::highlight(terminal-link){text-decoration:underline} #terminal[data-link] .term-grid, #terminal[data-link] .term-grid *{cursor:pointer}'
  document.head.appendChild(style)
  function clear() {
    if (!container.hasAttribute('data-link')) return
    CSS.highlights?.delete('terminal-link')
    container.removeAttribute('data-link')
  }
  function cancel() {
    clear()
    position = undefined
    pressed = undefined
  }
  window.terminalConfigureLinks = (preferences, isLocal) => {
    cancel()
    prefs = preferences
    local = isLocal
  }
  function onPressedLink(x: number, y: number) {
    if (!pressed) return false
    const end = hit(container, x, y, local)
    return (
      !!end &&
      pressed.key === end.key &&
      pressed.row === end.row &&
      pressed.offset === end.offset &&
      pressed.value === end.value
    )
  }
  function hover(event: MouseEvent | KeyboardEvent) {
    clear()
    // A program can own motion even when the preference allows link clicks.
    if (
      !prefs ||
      !position ||
      (tracking() && !event.shiftKey) ||
      !ownsTerminalClick(prefs, event, false)
    )
      return
    const match = hit(container, position.x, position.y, local)
    if (!match) return
    if (CSS.highlights) CSS.highlights.set('terminal-link', new Highlight(match.range))
    container.setAttribute('data-link', '')
  }
  window.addEventListener('blur', cancel)
  container.addEventListener('mouseleave', cancel)
  container.addEventListener('scroll', clear, true)
  window.addEventListener(
    'keydown',
    (event) => {
      if (!event.repeat) hover(event)
    },
    true,
  )
  window.addEventListener('keyup', hover, true)
  window.addEventListener(
    'mousemove',
    (event) => {
      if (pressed && !onPressedLink(event.clientX, event.clientY)) pressed = undefined
      position = { x: event.clientX, y: event.clientY }
      if (event.buttons && !pressed) return clear()
      hover(event)
    },
    true,
  )
  window.addEventListener(
    'mousedown',
    (event) => {
      if (
        !event.isTrusted ||
        event.button !== 0 ||
        event.defaultPrevented ||
        !prefs ||
        !ownsTerminalClick(prefs, event, tracking())
      )
        return
      pressed = hit(container, event.clientX, event.clientY, local)
      if (!pressed) return
      event.preventDefault()
      event.stopImmediatePropagation()
    },
    true,
  )
  window.addEventListener(
    'mouseup',
    (event) => {
      if (!pressed || event.button !== 0 || !event.isTrusted) return
      event.preventDefault()
      event.stopImmediatePropagation()
      if (onPressedLink(event.clientX, event.clientY))
        send({ type: 'openTerminalLink', value: pressed.value })
      pressed = undefined
      clear()
    },
    true,
  )
}
