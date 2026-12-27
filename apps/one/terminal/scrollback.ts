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
    const width = row < 0 ? core.getScrollbackLineLen(-row - 1) : cols
    let text = ''
    for (let col = 0; col < width; col++) {
      const cell = row < 0 ? core.getScrollbackCell(-row - 1, col) : core.getCell(row, col)
      // Ghostty exposes SGR 8 conceal as WTERM_FLAG_INVISIBLE.
      if (cell.width !== 0) text += cell.flags & 0x40 ? ' ' : String.fromCodePoint(cell.char || 32)
    }
    lines.push(text.trimEnd())
  }
  return lines.join('\n')
}
