import type { GhosttyCore } from '@wterm/ghostty'

// Rust's TERMINAL_SCROLLBACK_LINES excludes the live viewport. Ghostty budgets
// pages in bytes, so allow room for 10k rows through 500 columns. Pages grow on demand.
export const historyRows = 10_000
export const historyBytes = 64 * 1024 * 1024

export function terminalScrollback(core: GhosttyCore, limit = Infinity): string {
  const lines: string[] = []
  const history = core.usingAltScreen() ? 0 : Math.min(historyRows, core.getScrollbackCount())
  const rows = core.getRows()
  const cols = core.getCols()
  // Ghostty indexes history backwards from the top of the visible screen.
  for (let row = Math.max(-history, rows - limit); row < rows; row++) {
    lines.push(readRow(core, row, cols))
  }
  return lines.join('\n')
}

function readRow(core: GhosttyCore, row: number, cols: number) {
  const width = row < 0 ? core.getScrollbackLineLen(-row - 1) : cols
  let text = ''
  for (let col = 0; col < width; col++) {
    const cell = row < 0 ? core.getScrollbackCell(-row - 1, col) : core.getCell(row, col)
    // Ghostty exposes SGR 8 conceal as WTERM_FLAG_INVISIBLE.
    if (cell.width !== 0) text += cell.flags & 0x40 ? ' ' : String.fromCodePoint(cell.char || 32)
  }
  return text.trimEnd()
}

// Command toasts reflect the live screen, never previous scrollback.
export function commandTail(core: GhosttyCore) {
  const lines: string[] = []
  const cols = core.getCols()
  for (let row = core.getRows() - 1; row >= 0 && lines.length < 3; row--) {
    const line = readRow(core, row, cols)
    if (line) lines.push(line)
  }
  return lines.reverse().join('\n')
}
