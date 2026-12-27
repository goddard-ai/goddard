const viewportHeight = 400 - 2 * (7 + 1)
const expanderHeight = 20 + 4

// Always measure against the full viewport so the control doesn't keep
// itself visible after wrapping changes.
export function userMessageLayout(height: number, expanded: boolean) {
  const clipped = !expanded && height > viewportHeight + 0.5
  return {
    clipped,
    maxHeight: expanded ? undefined : viewportHeight - (clipped ? expanderHeight : 0),
  }
}
