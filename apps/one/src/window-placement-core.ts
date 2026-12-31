type Frame = { x: number; y: number; width: number; height: number }

export function legacyWindowPlacement(state: unknown) {
  if (
    !state ||
    typeof state !== 'object' ||
    !('app_state_version' in state) ||
    state.app_state_version !== 1 ||
    !('window_state' in state)
  )
    return null
  const saved = state.window_state as Frame & { maximized?: boolean; display?: string }
  if (!saved || ![saved.x, saved.y, saved.width, saved.height].every(Number.isFinite)) return null
  return {
    x: saved.x,
    y: saved.y,
    width: Math.max(980, saved.width),
    height: Math.max(680, saved.height),
    maximized: saved.maximized === true,
    display: typeof saved.display === 'string' ? saved.display : null,
  }
}

// GPUI offsets run down from the display's top left. AppKit window origins
// run up from the primary display's bottom left. Keep a draggable titlebar.
export function windowFrame(saved: Frame, screen: Frame) {
  const { width, height } = saved
  const x = Math.max(160 - width, Math.min(saved.x, Math.max(0, screen.width - 160)))
  const y = Math.max(0, Math.min(saved.y, Math.max(0, screen.height - 22)))
  return { x: screen.x + x, y: screen.y + screen.height - y - height, width, height }
}
