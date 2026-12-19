type NavigationKey = {
  key: string
  ctrlKey: boolean
  metaKey: boolean
  altKey: boolean
  shiftKey: boolean
  isComposing: boolean
}

/** Desktop finder selection: single steps wrap; pages and boundaries clamp. */
export function fileFinderSelection(
  event: NavigationKey,
  selected: number,
  length: number,
): number | null {
  if (event.isComposing || event.metaKey || event.altKey) return null
  const key = event.key.toLowerCase()
  let action: 'next' | 'previous' | 'first' | 'last' | 'pageUp' | 'pageDown' | undefined
  if (event.ctrlKey && !event.shiftKey && key === 'n') action = 'next'
  else if (event.ctrlKey && !event.shiftKey && key === 'p') action = 'previous'
  else if (!event.ctrlKey && key === 'tab') action = event.shiftKey ? 'previous' : 'next'
  else if (!event.ctrlKey && !event.shiftKey) {
    if (key === 'arrowdown') action = 'next'
    else if (key === 'arrowup') action = 'previous'
    else if (key === 'home') action = 'first'
    else if (key === 'end') action = 'last'
    else if (key === 'pageup') action = 'pageUp'
    else if (key === 'pagedown') action = 'pageDown'
  }
  if (!action) return null
  if (length <= 0) return 0
  const index = Math.max(0, Math.min(selected, length - 1))
  switch (action) {
    case 'next':
      return (index + 1) % length
    case 'previous':
      return (index + length - 1) % length
    case 'first':
      return 0
    case 'last':
      return length - 1
    case 'pageUp':
      return Math.max(0, index - 7)
    case 'pageDown':
      return Math.min(length - 1, index + 7)
  }
}
