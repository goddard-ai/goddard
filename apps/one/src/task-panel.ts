export type GitRecoveryPanel = 'landing' | 'sync'
export type TaskPanel = 'git' | 'right' | 'chooser' | 'files' | GitRecoveryPanel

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
  return document.querySelector(
    'aside[aria-label="Plan"], aside[aria-label="Git"], aside[aria-label="Open a surface"], aside[aria-label="Files"], aside[aria-label="Pasted text"]:not([hidden])',
  ) as HTMLElement | null
}

export function focusReviewTree(
  tree: Pick<HTMLElement, 'closest' | 'focus'> | null,
  active: Element | null = document.activeElement,
) {
  if (!tree) return
  const panel = tree.closest('aside')
  if (panel && active === panel) tree.focus()
}

const choices = [
  { id: 'browser', label: 'Browser', description: 'Open a local app or URL' },
  { id: 'terminal', label: 'Terminal', description: 'Start a shell in this workspace' },
  { id: 'files', label: 'Files', description: 'Browse and read workspace files' },
  { id: 'review', label: 'Review', description: 'Review file changes' },
] as const
export type PanelChoice = (typeof choices)[number]['id']

export function panelChoices(managed: boolean, terminal: boolean) {
  return choices.filter(
    ({ id }) => id === 'browser' || (!managed && (terminal || id !== 'terminal')),
  )
}

export function rightPanelOpen(panel: TaskPanel | null) {
  return panel === 'right' || panel === 'chooser' || panel === 'files'
}

// Direct file and review requests bypass the chooser, preserving an open Git panel.
export function requestedTaskPanel(panel: TaskPanel | null): TaskPanel {
  return panel && !rightPanelOpen(panel) ? panel : 'right'
}

// Command-W addresses the topmost workspace surface. A floating terminal
// only closes its shell when the pane itself has focus.
export function workspaceCloseTarget(state: {
  blocked: boolean
  projectFile: boolean
  floating: boolean
  paneFocused: boolean
  panel: TaskPanel | null
  mainTerminal: boolean
  tab: boolean
}) {
  if (state.blocked) return 'blocked'
  if (state.projectFile) return 'project'
  if (state.floating) return state.paneFocused ? 'pane' : 'dismiss'
  if (state.panel === 'git' || state.panel === 'chooser') return 'hide'
  if (recoveryPanel(state.panel)) return 'blocked'
  if (state.mainTerminal) return 'main'
  if (state.tab) return 'tab'
  return state.panel ? 'hide' : 'window'
}
