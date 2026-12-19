import type { GhosttyCore } from '@wterm/ghostty'

export function terminalScrollback(core: GhosttyCore): string {
  const lines: string[] = []
  const history = core.usingAltScreen() ? 0 : core.getScrollbackCount()
  const rows = core.getRows()
  const cols = core.getCols()
  // Ghostty indexes history backwards from the top of the visible screen.
  for (let row = -history; row < rows; row++) {
    const width = row < 0 ? core.getScrollbackLineLen(-row - 1) : cols
    let text = ''
    for (let col = 0; col < width; col++) {
      const cell = row < 0 ? core.getScrollbackCell(-row - 1, col) : core.getCell(row, col)
      if (cell.width !== 0) text += String.fromCodePoint(cell.char || 32)
    }
    lines.push(text.trimEnd())
  }
  return lines.join('\n')
}
