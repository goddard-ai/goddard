type PaletteKey = Pick<
  KeyboardEvent,
  'key' | 'shiftKey' | 'metaKey' | 'altKey' | 'ctrlKey' | 'defaultPrevented'
>

export function paletteKey(
  event: PaletteKey,
  composing: boolean,
  elapsedMs: number,
  index: number,
  count: number,
): number | 'dismiss' | 'confirm' | 'consume' | null {
  if (composing || event.defaultPrevented || event.metaKey || event.altKey) return null
  const { key, ctrlKey, shiftKey } = event
  if (ctrlKey && (shiftKey || !['n', 'p'].includes(key.toLowerCase()))) return null
  if (shiftKey && key !== 'Tab' && key !== 'Enter') return null
  if (key === 'Escape') return 'dismiss'
  // A fast Enter after Command-K belongs to the terminal scrollback chord.
  // Shift-Enter is reserved for the Sync branch project picker.
  if (key === 'Enter') return shiftKey || elapsedMs < 250 || !count ? 'consume' : 'confirm'
  const last = count - 1
  const current = Math.min(last, Math.max(0, index))
  switch (ctrlKey ? key.toLowerCase() : key) {
    case 'Home':
      return count ? 0 : 'consume'
    case 'End':
      return count ? last : 'consume'
    case 'PageUp':
      return count ? Math.max(0, current - 7) : 'consume'
    case 'PageDown':
      return count ? Math.min(last, current + 7) : 'consume'
    case 'ArrowUp':
    case 'ArrowDown':
    case 'Tab':
    case 'n':
    case 'p': {
      if (!ctrlKey && (key === 'n' || key === 'p')) return null
      if (!count) return 'consume'
      const backwards = shiftKey || key === 'ArrowUp' || (ctrlKey && key.toLowerCase() === 'p')
      return (current + (backwards ? -1 : 1) + count) % count
    }
    default:
      return null
  }
}
