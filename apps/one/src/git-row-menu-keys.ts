export function opensRowMenu(
  event: Pick<
    KeyboardEvent,
    'key' | 'shiftKey' | 'ctrlKey' | 'altKey' | 'metaKey' | 'defaultPrevented'
  >,
  composing?: boolean,
) {
  if (event.defaultPrevented || composing || event.ctrlKey || event.altKey || event.metaKey)
    return false
  return event.shiftKey ? event.key === 'F10' : event.key === 'ContextMenu'
}

export function rowMenuIndex(
  items: readonly { disabled?: boolean }[],
  current: number,
  key: string,
) {
  if (key !== 'ArrowDown' && key !== 'ArrowUp' && key !== 'Home' && key !== 'End') return null
  const step = key === 'ArrowUp' || key === 'End' ? -1 : 1
  let index = key === 'Home' ? -1 : key === 'End' || (current < 0 && step < 0) ? 0 : current
  for (let i = 0; i < items.length; i++) {
    index = (index + step + items.length) % items.length
    if (!items[index]!.disabled) return index
  }
  return null
}
