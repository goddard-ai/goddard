/** Escape hides an idle docked shell; a running shell receives the first press. */
export function createTerminalEscape() {
  let docked = false
  let running = false
  let armedUntil = 0
  return {
    configure(nextDocked: boolean, nextRunning: boolean, deadline?: number) {
      docked = nextDocked
      running = nextRunning
      if (!docked || !running) armedUntil = 0
      else if (deadline !== undefined) armedUntil = deadline
    },
    press(now: number): 'ignore' | 'arm' | 'hide' {
      if (!docked) return 'ignore'
      if (!running || (armedUntil !== 0 && now < armedUntil)) {
        armedUntil = 0
        return 'hide'
      }
      armedUntil = now + 3000
      return 'arm'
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
