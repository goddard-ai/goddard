import {
  visibleTerminalMatches,
  findTerminalMatches,
  terminalMatchIndex,
  type TerminalMatch,
} from './find'

function locate(row: Element, offset: number): [Node, number] | undefined {
  const walker = document.createTreeWalker(row, NodeFilter.SHOW_TEXT)
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const length = node.nodeValue?.length ?? 0
    if (offset <= length) return [node, offset]
    offset -= length
  }
}

function rangeFor(rows: Element[], match: TerminalMatch) {
  const start = locate(rows[match.start.row], match.start.offset)
  const end = locate(rows[match.end.row], match.end.offset)
  if (!start || !end) return
  const range = document.createRange()
  range.setStart(...start)
  range.setEnd(...end)
  return range
}

export function installTerminalFind(container: HTMLElement, send: (message: unknown) => void) {
  let query = ''
  let current: number | null = null
  let steps = 0
  let reveal = false
  let timer: ReturnType<typeof setTimeout> | undefined
  let rows: Element[] = []
  let result: ReturnType<typeof findTerminalMatches> | undefined
  const observer = new MutationObserver(schedule)
  const style = document.createElement('style')
  style.textContent =
    '::highlight(terminal-match){background-color:color-mix(in srgb,var(--term-color-3) 25%,transparent);color:var(--term-fg)}::highlight(terminal-active){background-color:var(--term-fg);color:var(--term-bg)}'
  document.head.append(style)
  function clear() {
    CSS.highlights?.delete('terminal-match')
    CSS.highlights?.delete('terminal-active')
  }
  let frame: number | undefined
  let lastReport = ''
  function paint() {
    frame = undefined
    if (!result || !CSS.highlights) return
    clear()
    if (!rows.length || !result.matches.length) return
    // WTerm uses a fixed, possibly fractional row height. Measure once per
    // scroll frame, without forcing layout for every match in history.
    const top = rows[0].getBoundingClientRect()
    if (!top.height) return
    const viewport = container.getBoundingClientRect()
    const first = Math.floor((viewport.top - top.top) / top.height) - 1
    const last = Math.ceil((viewport.bottom - top.top) / top.height)
    const highlights = new Highlight()
    const active = current === null ? null : result.matches[current]
    for (const match of visibleTerminalMatches(result.matches, first, last)) {
      const range = rangeFor(rows, match)
      if (!range) continue
      if (match === active) CSS.highlights.set('terminal-active', new Highlight(range))
      else highlights.add(range)
    }
    CSS.highlights.set('terminal-match', highlights)
  }
  function requestPaint() {
    if (frame === undefined && result) frame = requestAnimationFrame(paint)
  }
  const resize = new ResizeObserver(requestPaint)
  function select() {
    if (!result) return
    current = terminalMatchIndex(result.matches.length, current, steps)
    steps = 0
    if (current !== null && reveal) {
      const match = result.matches[current]
      rows[match.end.row].scrollIntoView({ block: 'nearest' })
      rows[match.start.row].scrollIntoView({ block: 'nearest' })
    }
    reveal = false
    requestPaint()
    const report = [current, result.matches.length, result.limited].join('/')
    if (report === lastReport) return
    lastReport = report
    send({
      type: 'findResult',
      query,
      current,
      total: result.matches.length,
      limited: result.limited,
    })
  }
  function schedule() {
    result = undefined
    if (!query || timer !== undefined) return
    timer = setTimeout(() => {
      timer = undefined
      rows = Array.from(container.querySelectorAll('.term-grid .term-row'))
      result = findTerminalMatches(
        rows.map((row) => row.textContent ?? ''),
        query,
      )
      select()
    }, 90)
  }
  return (text: string, step = 0) => {
    if (text !== query) {
      observer.disconnect()
      resize.disconnect()
      container.removeEventListener('scroll', requestPaint)
      if (frame !== undefined) cancelAnimationFrame(frame)
      frame = undefined
      lastReport = ''
      clearTimeout(timer)
      timer = undefined
      query = text
      current = null
      steps = 0
      rows = []
      result = undefined
      clear()
      if (query) {
        resize.observe(container)
        container.addEventListener('scroll', requestPaint, { passive: true })
        observer.observe(container, { childList: true, characterData: true, subtree: true })
      }
    }
    if (!query) return
    reveal = true
    steps += step
    if (result) select()
    else schedule()
  }
}
