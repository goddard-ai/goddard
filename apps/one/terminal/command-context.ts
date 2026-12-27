import type { GhosttyCore } from '@wterm/ghostty'
import { terminalScrollback } from './scrollback'

// Match TerminalView::command_bar_scrollback, including its UTF-8 tail limit.
export function commandContext(core: GhosttyCore) {
  const text = terminalScrollback(core, 60)
  const bytes = new TextEncoder().encode(text)
  let start = bytes.length - 12 * 1024
  if (start <= 0) return text
  while ((bytes[start]! & 0xc0) === 0x80) start++
  return new TextDecoder().decode(bytes.subarray(start))
}
