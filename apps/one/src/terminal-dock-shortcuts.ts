import { shortcutResolver } from './composer-shortcuts'
import type { Binding } from './shortcut-sequence'

export type DockAction = 'close-docked' | 'dismiss-docked'

export function terminalDockBindings(bytes?: ArrayBuffer): Binding<DockAction>[] {
  const resolve = shortcutResolver(bytes)
  const dock = 'DockedTerminal'
  const dismiss = 'DockedTerminal && !TerminalCommandBar && !Menu'
  return [
    ...resolve('terminal.close_docked', dock, dock, ['secondary', 'w']).map((keys) => ({
      action: 'close-docked' as const,
      keys,
    })),
    ...resolve('terminal.dismiss_docked', dismiss, dismiss, ['escape']).map((keys) => ({
      action: 'dismiss-docked' as const,
      keys,
    })),
  ]
}

// WebKit posts asynchronously. A pane can change surfaces before its message arrives.
export function terminalCloseTarget(shortcut: 'close' | 'close-docked', floating: boolean) {
  if (shortcut === 'close-docked') return floating ? 'pane' : null
  return floating ? null : 'group'
}
