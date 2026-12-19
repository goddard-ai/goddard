/** The desktop reveals alternate sidebar details only after a short Option hold. */
export function createSidebarOptionPeek(
  show: (held: boolean) => void,
  schedule: (callback: () => void, delay: number) => ReturnType<typeof setTimeout> = setTimeout,
  cancel: (timer: ReturnType<typeof setTimeout>) => void = clearTimeout,
) {
  let down = false
  let generation = 0
  let timer: ReturnType<typeof setTimeout> | undefined
  function clear() {
    down = false
    generation++
    if (timer !== undefined) cancel(timer)
    timer = undefined
    show(false)
  }
  return {
    update(alt: boolean) {
      if (!alt) return clear()
      if (down) return
      down = true
      const expected = ++generation
      timer = schedule(() => {
        if (down && generation === expected) {
          timer = undefined
          show(true)
        }
      }, 300)
    },
    clear,
    dispose() {
      down = false
      generation++
      if (timer !== undefined) cancel(timer)
      timer = undefined
    },
  }
}
