import type { GhosttyCore } from '@wterm/ghostty'

/** Move the existing cursor row intact, including styled cells after the cursor. */
export function clearScrollbackSequence(core: GhosttyCore): string {
  if (core.usingAltScreen()) return ''
  const { row, col } = core.getCursor()
  const scroll = row > 0 ? `\x1b[${row}S` : ''
  const below = core.getRows() > 1 ? '\x1b[2;1H\x1b[J' : ''
  return `${scroll}${below}\x1b[1;${col + 1}H\x1b[3J`
}
