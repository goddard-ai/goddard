/** Preserve shell control keys that the terminal renderer otherwise treats as clipboard shortcuts. */
export function shellControlKey(event: {
  key: string
  ctrlKey: boolean
  metaKey: boolean
  altKey: boolean
  shiftKey: boolean
  isComposing: boolean
}): string | null {
  if (!event.ctrlKey || event.metaKey || event.altKey || event.shiftKey || event.isComposing)
    return null
  if (event.key === 'c') return '\x03'
  if (event.key === 'v') return '\x16'
  return null
}
