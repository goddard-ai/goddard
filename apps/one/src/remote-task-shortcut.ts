// Called after the desktop shortcut handler has excluded dialogs, Ctrl and IME input.
export function remoteTaskShortcut(
  event: Pick<KeyboardEvent, 'key' | 'code' | 'altKey' | 'shiftKey' | 'repeat'>,
  terminalFocused: boolean,
) {
  if (event.shiftKey || event.repeat) return null
  const key = event.key.toLowerCase()
  if (!event.altKey) return key === 'l' ? 'composer' : null
  if (key === 'u' || event.code === 'KeyU') return 'unread'
  if (!terminalFocused && (key === 'p' || event.code === 'KeyP')) return 'pin'
  return null
}
