export type GitRecoveryPanel = 'landing' | 'sync'
export type TaskPanel = 'git' | 'right' | GitRecoveryPanel

export function recoveryPanel(panel: TaskPanel | null) {
  return panel === 'landing' || panel === 'sync' ? panel : undefined
}

export function taskPanelShortcut(
  event: Pick<KeyboardEvent, 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey' | 'code' | 'key'>,
  gitEnabled: boolean,
): TaskPanel | null {
  if (!event.metaKey || event.ctrlKey || !event.altKey || event.shiftKey) return null
  // Option can change the produced character on macOS.
  if (event.code === 'KeyB' || event.key.toLowerCase() === 'b') return 'right'
  if (gitEnabled && (event.code === 'KeyG' || event.key.toLowerCase() === 'g')) return 'git'
  return null
}

export function taskPanelElement() {
  return document.querySelector('aside[aria-label="Git"]') as HTMLElement | null
}

export function focusReviewTree(
  tree: Pick<HTMLElement, 'closest' | 'focus'> | null,
  active: Element | null = document.activeElement,
) {
  if (!tree) return
  const panel = tree.closest('aside')
  if (panel && active === panel) tree.focus()
}
