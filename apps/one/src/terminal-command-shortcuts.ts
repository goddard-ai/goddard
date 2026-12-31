import { shortcutResolver, type ShortcutKey } from './composer-shortcuts'
import { optionLetter, shortcutLabel, shortcutSequence, type Binding } from './shortcut-sequence'

type Action = 'confirm' | 'run' | 'dismiss'

export function terminalCommandShortcuts(bytes?: ArrayBuffer) {
  const resolve = shortcutResolver(bytes)
  const input = 'TerminalCommandBar > TextInput'
  function bind(action: Action, context: string, ...defaults: string[]): Binding<Action>[] {
    return resolve('terminal.command_bar.' + action, context, context, defaults).map((keys) => ({
      action,
      keys,
    }))
  }
  const bindings = [
    ...bind('confirm', input, 'enter'),
    ...bind('run', input, 'secondary', 'enter'),
    ...bind('dismiss', input, 'escape'),
  ]
  const bar = bind('dismiss', 'TerminalCommandBar', 'escape')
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
