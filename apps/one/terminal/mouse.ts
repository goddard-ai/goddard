import type { GhosttyCore } from '@wterm/ghostty'

type Encoding = ReturnType<GhosttyCore['mouseEncoding']>
type Tracking = ReturnType<GhosttyCore['mouseTracking']>
type Cell = { col: number; row: number }
type Pointer = Pick<MouseEvent, 'button' | 'buttons' | 'altKey' | 'ctrlKey' | 'shiftKey'>

// One-based coordinates. Legacy X10 is a byte protocol even above column 95.
export function mouseReport(
  encoding: Encoding,
  { col, row }: Cell,
  button: number,
  release: boolean,
  modifiers: number,
) {
  if (row < 1 || col < 1) return ''
  if (encoding === 'sgr') return `\x1b[<${button + modifiers};${col};${row}${release ? 'm' : 'M'}`
  const utf8 = encoding === 'utf8'
  const max = utf8 ? 2015 : 223
  if (row > max || col > max) return ''
  function coordinate(n: number) {
    const value = 32 + n
    return utf8 && value >= 128
      ? String.fromCharCode(0xc0 | (value >> 6), 0x80 | (value & 63))
      : String.fromCharCode(value)
  }
  return (
    '\x1b[M' +
    String.fromCharCode(32 + (release ? 3 : button) + modifiers) +
    coordinate(col) +
    coordinate(row)
  )
}

export class TerminalMouse {
  private last?: Cell
  private lines = 0

  reset() {
    this.last = undefined
    this.lines = 0
  }

  report(
    mode: Tracking,
    encoding: Encoding,
    cell: Cell,
    event: Pointer,
    kind: 'press' | 'release' | 'move' | 'wheel',
    delta = 0,
  ) {
    if (kind === 'release') this.last = undefined
    if (!mode || event.shiftKey || cell.row < 1) return ''
    const mods = (event.altKey ? 8 : 0) | (event.ctrlKey ? 16 : 0)
    if (kind === 'wheel') {
      this.lines += delta
      const count = Math.trunc(this.lines)
      this.lines -= count
      if (!count) return ''
      return mouseReport(encoding, cell, count < 0 ? 64 : 65, false, mods).repeat(
        Math.min(1024, Math.abs(count)),
      )
    }
    if (kind === 'move') {
      if (mode === 1000 || (mode === 1002 && !event.buttons)) return ''
      if (this.last?.col === cell.col && this.last.row === cell.row) return ''
      const button = event.buttons & 1 ? 32 : event.buttons & 4 ? 33 : event.buttons & 2 ? 34 : 35
      if (button === 35 && event.buttons) return ''
      this.last = cell
      return mouseReport(encoding, cell, button, false, mods)
    }
    if (event.button > 2) return ''
    return mouseReport(encoding, cell, event.button, kind === 'release', mods)
  }
}
