import { desktopText, type DesktopLocale } from './desktop-language'

export type GitRecoveryPanel = 'landing' | 'sync'
export type TaskPanel = 'git' | 'right' | 'chooser' | 'files' | GitRecoveryPanel

export function recoveryPanel(panel: TaskPanel | null) {
  return panel === 'landing' || panel === 'sync' ? panel : undefined
}

export function panelShortcutAvailable(
  action: 'git' | 'right',
  gitEnabled: boolean,
  taskAvailable: boolean,
  tabs: number,
) {
  return action === 'git' ? gitEnabled && taskAvailable : taskAvailable || tabs > 0
}

export function taskPanelElement() {
  return document.querySelector(
    'aside[data-boss-resources], aside[data-boss-goals], aside[data-boss-commits], aside[aria-label="Plan"], aside[aria-label="Git"], aside[data-panel-chooser], aside[aria-label="Files"], aside[data-pasted-text-panel]:not([hidden])',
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

const choices = ['browser', 'terminal', 'files', 'review'] as const
export type PanelChoice = (typeof choices)[number]

export function panelChoices(managed: boolean, terminal: boolean, locale: DesktopLocale = 'en') {
  return choices
    .filter(id => id === 'browser' || (!managed && (terminal || id !== 'terminal')))
    .map(id => {
      const key = id === 'review' ? 'diff' : id
      return {
        id,
        label: desktopText(locale, `right_panel.${key}`),
        description: desktopText(locale, `right_panel.${key}_description`),
      }
    })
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
  // A standalone Git panel can cover a parked tab. Undefined follows the
  // selected tab, including Git, so Close removes it rather than hiding it.
  mode: TaskPanel | null | undefined
  mainTerminal: boolean
  tab: boolean
}) {
  if (state.blocked) return 'blocked'
  if (state.projectFile) return 'project'
  if (state.floating) return state.paneFocused ? 'pane' : 'dismiss'
  if (state.mode === 'git' || state.mode === 'chooser') return 'hide'
  if (recoveryPanel(state.mode ?? null)) return 'blocked'
  if (state.mainTerminal) return 'main'
  if (state.tab) return 'tab'
  return state.mode ? 'hide' : 'window'
}
