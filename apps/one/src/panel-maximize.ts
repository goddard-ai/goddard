import { shortcutResolver, type ShortcutKey } from './composer-shortcuts'
import { optionLetter, shortcutSequence } from './shortcut-sequence'

export type MaximizedTabs = Readonly<Record<string, string>>

export function setMaximizedTab(tabs: MaximizedTabs, scope: string, id?: string): MaximizedTabs {
  if (tabs[scope] === id) return tabs
  if (id) return { ...tabs, [scope]: id }
  const next = { ...tabs }
  delete next[scope]
  return next
}

// Do not write this width to either of the user's docked width preferences.
export function maximizedPanelWidth(workspace: number, sidebar: number) {
  return Math.max(0, workspace - sidebar)
}

export function panelExitShortcut(bytes?: ArrayBuffer) {
  const context = 'PanelFullscreen && !Terminal'
  const bindings = shortcutResolver(bytes)('editor.exit_panel_fullscreen', context, context, ['escape'])
    .map(keys => ({ action: 'restore' as const, keys }))
  const sequence = shortcutSequence<'restore'>()
  return {
    reset: sequence.reset,
    match(event: ShortcutKey & { code?: string; repeat?: boolean; defaultPrevented?: boolean },
      composing: boolean, inPanel: boolean) {
      if (!inPanel) {
        sequence.reset()
        return null
      }
      return sequence.match(optionLetter(event), composing, bindings)
    },
  }
}
