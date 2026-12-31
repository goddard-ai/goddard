type ModifierEvent = Pick<KeyboardEvent, 'key' | 'metaKey' | 'altKey' | 'shiftKey' | 'ctrlKey'>

export function sidebarShortcutLabel(ids: readonly string[], id: string) {
  const index = ids.indexOf(id)
  return index >= 0 && index < 9 ? `⌘${index + 1}` : null
}

export function createSidebarShortcutHold(
  show: (visible: boolean) => void,
  schedule: (callback: () => void, delay: number) => ReturnType<typeof setTimeout> = setTimeout,
  cancel: (timer: ReturnType<typeof setTimeout>) => void = clearTimeout,
) {
  let spent = false
  let active = false
  let generation = 0
  let timer: ReturnType<typeof setTimeout> | undefined
  function hide() {
    if (!active) return
    active = false
    generation++
    if (timer !== undefined) cancel(timer)
    timer = undefined
    show(false)
  }
  function clear() {
    spent = false
    hide()
  }
  function update(event: ModifierEvent, down: boolean) {
    if (!event.metaKey) return clear()
    const modifier = ['Meta', 'Shift', 'Alt', 'Control', 'Fn', 'CapsLock'].includes(event.key)
    // A claimed or unclaimed chord spends the entire Command hold.
    if (!modifier && down) spent = true
    if (spent || event.shiftKey || event.altKey || event.ctrlKey) return hide()
    if (active || !modifier) return
    active = true
    const current = ++generation
    timer = schedule(() => {
      if (generation !== current) return
      timer = undefined
      show(true)
    }, 400)
  }
  return { update, clear }
}
