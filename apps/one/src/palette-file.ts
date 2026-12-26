const lineJumpTargets = new Set<() => void>()

export function registerLineJump(open: () => void) {
  lineJumpTargets.add(open)
  return () => { lineJumpTargets.delete(open) }
}

export function paletteLineJump() {
  if (lineJumpTargets.size !== 1) return null
  const [target] = lineJumpTargets
  return () => {
    if (target && lineJumpTargets.size === 1 && lineJumpTargets.has(target)) target()
  }
}
