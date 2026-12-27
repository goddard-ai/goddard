import { rangeFor } from './find.web'
import { ownsTerminalClick, rowLinks, type LinkPreferences } from './links'

declare global {
  interface Window {
    terminalConfigureLinks?: (prefs: LinkPreferences, local: boolean) => void
  }
}

// WTerm renders padded rows. Follow occupied final cells across soft wraps
// using the same convention as terminal search, bounded like the desktop.
function hit(container: HTMLElement, x: number, y: number, local: boolean) {
  const row = document.elementFromPoint(x, y)?.closest('.term-row')
  if (!row || !container.contains(row)) return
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
      return { range, value: link.value, row: rows[start.row], offset: start.offset }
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
  function hover(event: MouseEvent | KeyboardEvent) {
    clear()
    if (!prefs || !position || !ownsTerminalClick(prefs, event, tracking())) return
    const match = hit(container, position.x, position.y, local)
    if (!match) return
    if (CSS.highlights) CSS.highlights.set('terminal-link', new Highlight(match.range))
    container.setAttribute('data-link', '')
  }
  window.addEventListener('blur', cancel)
  container.addEventListener('mouseleave', () => {
    position = undefined
    clear()
  })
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
      position = { x: event.clientX, y: event.clientY }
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
      const start = pressed
      pressed = undefined
      clear()
      const end = hit(container, event.clientX, event.clientY, local)
      if (end && start.row === end.row && start.offset === end.offset && start.value === end.value)
        send({ type: 'openTerminalLink', value: start.value })
    },
    true,
  )
}
