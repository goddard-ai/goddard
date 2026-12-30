// Strip embedded escapes so clipboard text cannot end a bracketed paste.
export function terminalPaste(text: string, bracketed: boolean) {
  return bracketed ? '\x1b[200~' + text.replaceAll('\x1b', '') + '\x1b[201~' : text
}
