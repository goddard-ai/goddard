import { findTerminalMatches, terminalMatchIndex, type TerminalMatch } from './find'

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
  function select() {
    if (!result) return
    current = terminalMatchIndex(result.matches.length, current, steps)
    steps = 0
    CSS.highlights?.delete('terminal-active')
    if (current !== null) {
      const match = result.matches[current]
      const range = rangeFor(rows, match)
      if (range && CSS.highlights) CSS.highlights.set('terminal-active', new Highlight(range))
      if (reveal) {
        rows[match.end.row].scrollIntoView({ block: 'nearest' })
        rows[match.start.row].scrollIntoView({ block: 'nearest' })
      }
    }
    reveal = false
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
      clear()
      if (CSS.highlights) {
        const highlights = new Highlight()
        for (const match of result.matches) {
          const range = rangeFor(rows, match)
          if (range) highlights.add(range)
        }
        CSS.highlights.set('terminal-match', highlights)
      }
      select()
    }, 90)
  }
  return (text: string, step = 0) => {
    if (text !== query) {
      observer.disconnect()
      clearTimeout(timer)
      timer = undefined
      query = text
      current = null
      steps = 0
      rows = []
      result = undefined
      clear()
      if (query)
        observer.observe(container, { childList: true, characterData: true, subtree: true })
    }
    if (!query) return
    reveal = true
    steps += step
    if (result) select()
    else schedule()
  }
}
