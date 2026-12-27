import type { GhosttyCore } from '@wterm/ghostty'
import { TerminalMouse } from './mouse'

export function installTerminalMouse(
  container: HTMLElement,
  tracking: GhosttyCore['mouseTracking'],
  core: GhosttyCore,
  cellWidth: () => number,
  focus: () => void,
  send: (value: unknown) => void,
) {
  const mouse = new TerminalMouse()
  let captured = false
  function reset() {
    captured = false
    mouse.reset()
  }
  function handle(event: MouseEvent, kind: 'press' | 'move' | 'release' | 'wheel') {
    const mode = tracking()
    if (!mode || event.shiftKey || event.defaultPrevented) return
    if ((kind === 'press' || kind === 'release') && event.button > 2) return
    if (kind === 'move' && (mode === 1000 || (!captured && (event.buttons || mode !== 1003))))
      return
    // Work backwards from the last live row so pointer motion never scans history.
    const bottom = container.querySelector('.term-grid')?.lastElementChild?.getBoundingClientRect()
    const width = cellWidth()
    if (!bottom?.height || width <= 0) return
    const row = core.getRows() + Math.floor((event.clientY - bottom.bottom) / bottom.height) + 1
    if (row < 1) return
    const col = Math.floor((event.clientX - bottom.left) / width) + 1
    const cell = {
      col: Math.max(1, Math.min(core.getCols(), col)),
      row: Math.min(core.getRows(), row),
    }
    if (kind === 'press') {
      captured = true
      focus()
    }
    if (kind !== 'move') event.preventDefault()
    const lines =
      event instanceof WheelEvent
        ? event.deltaY *
          (event.deltaMode === 0 ? 1 / bottom.height : event.deltaMode === 2 ? core.getRows() : 1)
        : 0
    const data = mouse.report(mode, core.mouseEncoding(), cell, event, kind, lines)
    if (data) send({ type: 'mouse', data })
  }
  container.addEventListener('mousedown', (event) => handle(event, 'press'), true)
  container.addEventListener('wheel', (event) => handle(event, 'wheel'), {
    capture: true,
    passive: false,
  })
  window.addEventListener('mousemove', (event) => {
    if (captured || (event.target instanceof Node && container.contains(event.target)))
      handle(event, 'move')
  })
  window.addEventListener('mouseup', (event) => {
    if (!captured) return
    handle(event, 'release')
    if (!event.buttons) reset()
  })
  window.addEventListener('blur', reset)
  return reset
}
