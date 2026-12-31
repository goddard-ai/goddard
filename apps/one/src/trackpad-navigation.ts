// GPUI measures net travel in trackpad device units, independent of natural scrolling.
export function trackpadNavigation(move: (direction: -1 | 1) => void) {
  let previous: { x: number; y: number } | undefined
  let interrupted: number | undefined
  let dx = 0
  let dy = 0
  let finished = false

  return (
    time: number,
    touching: number,
    began: number,
    ended: number,
    cancelled: boolean,
    x: number,
    y: number,
  ) => {
    if (began > 0 && began === touching) {
      previous = undefined
      interrupted = undefined
      dx = dy = 0
      finished = false
    }
    if (cancelled || touching + ended > 3) finished = true
    if (finished) return
    if (interrupted !== undefined && time - interrupted > 0.15) {
      previous = undefined
      dx = dy = 0
    }
    const last = began > 0 ? undefined : previous
    previous = touching === 3 ? { x, y } : undefined
    interrupted = touching < 3 ? (interrupted ?? time) : undefined
    if (touching + ended !== 3 || !last) return
    dx += x - last.x
    dy += y - last.y
    if (Math.abs(dx) < 20 || Math.abs(dx) < 1.5 * Math.abs(dy)) return
    finished = true
    move(dx < 0 ? -1 : 1)
  }
}
