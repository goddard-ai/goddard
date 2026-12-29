const finalBytes = new Map(
  Object.entries({
    ArrowUp: 'A',
    ArrowDown: 'B',
    ArrowRight: 'C',
    ArrowLeft: 'D',
    Home: 'H',
    End: 'F',
    F1: 'P',
    F2: 'Q',
    F3: 'R',
    F4: 'S',
  }),
)
const tildeKeys = new Map(
  Object.entries({
    Insert: 2,
    Delete: 3,
    PageUp: 5,
    PageDown: 6,
    F5: 15,
    F6: 17,
    F7: 18,
    F8: 19,
    F9: 20,
    F10: 21,
    F11: 23,
    F12: 24,
  }),
)

// When Option produces a glyph rather than a usable key, fall back to the
// physical ANSI key just as we do for letters and digits.
const punctuation = new Map([
  ['Backquote', '`'],
  ['Minus', '-'],
  ['Equal', '='],
  ['BracketLeft', '['],
  ['BracketRight', ']'],
  ['Backslash', '\\'],
  ['Semicolon', ';'],
  ['Quote', "'"],
  ['Comma', ','],
  ['Period', '.'],
  ['Slash', '/'],
])

// WebKit reports the composed glyph (or "Dead") for Option keys.
// Prefer a logical ASCII character when the layout already supplies one.
function optionKey(key: string, code?: string) {
  if (/^[\x20-\x7e]$/.test(key)) return key
  if (code && /^Key[A-Z]$/.test(code)) return code.slice(3).toLowerCase()
  if (code && /^Digit[0-9]$/.test(code)) return code.slice(5)
  if (code === 'Space') return ' '
  return code ? punctuation.get(code) ?? null : null
}

function controlByte(key: string) {
  if (/^[a-z]$/i.test(key)) return String.fromCharCode(key.toLowerCase().charCodeAt(0) - 96)
  if (key === ' ' || key === '@') return '\x00'
  if (key === '?') return '\x7f'
  if (key >= '[' && key <= '_') return String.fromCharCode(key.charCodeAt(0) - 64)
  return null
}

/** Match the macOS desktop's readline bindings before the web view handles navigation. */
export function shellControlKey(event: {
  key: string
  code?: string
  defaultPrevented?: boolean
  getModifierState?: (key: string) => boolean
  ctrlKey: boolean
  metaKey: boolean
  altKey: boolean
  shiftKey: boolean
  isComposing: boolean
}): string | null {
  if (event.isComposing || event.defaultPrevented) return null
  if (event.metaKey) {
    if (event.key === 'ArrowLeft') return '\x01'
    if (event.key === 'ArrowRight') return '\x05'
    if (event.key === 'Backspace') return '\x15'
    return null
  }
  const { key, altKey, ctrlKey, shiftKey } = event
  if (altKey && !shiftKey && !ctrlKey && !event.getModifierState?.('Fn')) {
    if (key === 'ArrowLeft') return '\x1bb'
    if (key === 'ArrowRight') return '\x1bf'
  }

  // Match terminal_key_bytes. WTerm already switches unmodified arrows
  // between CSI and SS3 with the application's cursor mode.
  const modifier = 1 + Number(shiftKey) + 2 * Number(altKey) + 4 * Number(ctrlKey)
  if (modifier !== 1) {
    const final = finalBytes.get(key)
    if (final) return `\x1b[1;${modifier}${final}`
    const number = tildeKeys.get(key)
    if (number) return `\x1b[${number};${modifier}~`
  } else if (key === 'Home' || key === 'End') {
    return key === 'Home' ? '\x1b[H' : '\x1b[F'
  }
  if (key === 'Enter' && shiftKey) return altKey ? '\x1b\r' : '\r'
  if (altKey) {
    const bare = optionKey(key, event.code)
    if (!bare) return null
    const text = ctrlKey ? controlByte(bare) : shiftKey ? bare.toUpperCase() : bare
    return text === null ? null : '\x1b' + text
  }
  // WTerm already encodes ordinary Control letters and bracket keys.
  if (ctrlKey && (key === ' ' || key === '@' || key === '?')) return controlByte(key)
  if (!event.ctrlKey || event.altKey || event.shiftKey) return null
  if (event.key === 'c') return '\x03'
  if (event.key === 'v') return '\x16'
  return null
}

export function terminalWindowShortcut(event: Parameters<typeof shellControlKey>[0]) {
  if (!event.metaKey || event.shiftKey || event.ctrlKey || event.altKey || event.isComposing)
    return null
  switch (event.key.toLowerCase()) {
    case 'w':
      return 'close'
    default:
      return null
  }
}
