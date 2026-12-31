/** Escape hides an idle docked shell; a running shell receives the first press. */
export function createTerminalEscape() {
  let docked = false
  let running = false
  let focusedBusy = false
  let armedUntil = 0
  return {
    configure(nextDocked: boolean, paneBusy: boolean, deadline?: number, groupBusy = paneBusy) {
      docked = nextDocked
      focusedBusy = paneBusy
      running = groupBusy || paneBusy
      if (!docked || !running) armedUntil = 0
      else if (deadline !== undefined) armedUntil = deadline
    },
    press(now: number): 'ignore' | 'arm' | 'arm-only' | 'hide' {
      if (!docked) return 'ignore'
      if (!running || (armedUntil !== 0 && now < armedUntil)) {
        armedUntil = 0
        return 'hide'
      }
      armedUntil = now + 3000
      return focusedBusy ? 'arm' : 'arm-only'
    },
    deadline() {
      return armedUntil
    },
    expire(now: number): boolean {
      if (!armedUntil || now < armedUntil) return false
      armedUntil = 0
      return true
    },
  }
}

// Every split shares the same confirmation, even when a busy pane is zoomed out of view.
export function terminalEscapeGroup(
  panes: readonly { id: string; shell: { running: boolean } }[],
  members: readonly string[],
  armed: { id: string; deadline: number } | null,
) {
  const busy = panes.some((pane) => pane.shell.running && members.includes(pane.id))
  const deadline = busy && armed && members.includes(armed.id) ? armed.deadline : 0
  return { busy, deadline }
}
