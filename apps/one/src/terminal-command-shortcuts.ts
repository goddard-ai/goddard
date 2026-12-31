import { terminalDockBindings } from './terminal-dock-shortcuts'
import { shortcutResolver, type ShortcutKey } from './composer-shortcuts'
import { optionLetter, shortcutLabel, shortcutSequence, type Binding } from './shortcut-sequence'

type Action = 'confirm' | 'run' | 'dismiss' | 'close'

export function terminalCommandShortcuts(bytes?: ArrayBuffer, floating = false) {
  const resolve = shortcutResolver(bytes)
  const input = 'TerminalCommandBar > TextInput'
  function bind(action: Action, context: string, ...defaults: string[]): Binding<Action>[] {
    return resolve('terminal.command_bar.' + action, context, context, defaults).map((keys) => ({
      action,
      keys,
    }))
  }
  // Close remains reachable over the editor. Dismiss Docked Terminal is
  // excluded by its catalog context so Escape only cancels the editor.
  const close = [
    ...resolve('app.close_window', '', '', ['secondary', 'w']),
    ...(floating
      ? terminalDockBindings(bytes).flatMap((row) =>
          row.action === 'close-docked' ? [row.keys] : [],
        )
      : []),
  ].map((keys) => ({ action: 'close' as const, keys }))
  const bindings = [
    ...close,
    ...bind('confirm', input, 'enter'),
    ...bind('run', input, 'secondary', 'enter'),
    ...bind('dismiss', input, 'escape'),
  ]
  const bar = [...close, ...bind('dismiss', 'TerminalCommandBar', 'escape')]
  const sequence = shortcutSequence<Action>()
  return {
    reset: sequence.reset,
    hint(action: Action) {
      const keys = bindings.findLast((row) => row.action === action)?.keys
      return keys && shortcutLabel(keys).replaceAll('↩', '↵').replaceAll('⎋', 'Esc')
    },
    match(
      event: ShortcutKey & { code?: string; repeat?: boolean; defaultPrevented?: boolean },
      composing: boolean,
      editing = true,
    ) {
      return sequence.match(optionLetter(event), composing, editing ? bindings : bar)
    },
  }
}
