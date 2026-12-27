/** Match the macOS desktop's readline bindings before the web view handles navigation. */
export function shellControlKey(event: {
  key: string
  ctrlKey: boolean
  metaKey: boolean
  altKey: boolean
  shiftKey: boolean
  isComposing: boolean
}): string | null {
  if (event.isComposing) return null
  if (event.metaKey) {
    if (event.key === 'ArrowLeft') return '\x01'
    if (event.key === 'ArrowRight') return '\x05'
    if (event.key === 'Backspace') return '\x15'
    return null
  }
  if (event.altKey && !event.shiftKey && !event.ctrlKey) {
    if (event.key === 'ArrowLeft') return '\x1bb'
    if (event.key === 'ArrowRight') return '\x1bf'
  }
  if (!event.ctrlKey || event.altKey || event.shiftKey) return null
  if (event.key === 'c') return '\x03'
  if (event.key === 'v') return '\x16'
  return null
}

export function terminalWindowShortcut(event: Parameters<typeof shellControlKey>[0]) {
  if (!event.metaKey || event.shiftKey || event.ctrlKey || event.altKey || event.isComposing) return null
  switch (event.key.toLowerCase()) {
    case 'w': return 'close'
    case 'k': return 'palette'
    case 'p': return 'finder'
    default: return null
  }
}
