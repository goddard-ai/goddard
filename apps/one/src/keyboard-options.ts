import { shortcutResolver, type ShortcutKey } from './composer-shortcuts'
import { optionLetter, shortcutSequence, type Binding } from './shortcut-sequence'

type Action = 'next' | 'previous' | 'confirm' | 'dismiss' | 'backward'
type Key = ShortcutKey & {
  code?: string
  repeat?: boolean
  isComposing?: boolean
  defaultPrevented?: boolean
}

export function keyboardOptions(bytes?: ArrayBuffer) {
  const resolve = shortcutResolver(bytes)
  const card = 'KeyboardOptions'
  const field = 'KeyboardOptions > TextInput'
  function bindings(context: string) {
    const rows: Binding<Action>[] = []
    function add(action: Action, command: string, scope: string, defaults: string[][]) {
      for (const keys of resolve(command, context, scope, defaults)) rows.push({ action, keys })
    }
    if (context === field) {
      add('next', 'menu.select_next', field, [['down']])
      add('previous', 'menu.select_previous', field, [['up']])
      add('confirm', 'menu.confirm', field, [['enter']])
      add('dismiss', 'menu.dismiss', field, [['escape']])
    }
    add('dismiss', 'menu.dismiss', card, [['escape'], ['secondary', 'escape']])
    return rows
  }
  const input = bindings(field)
  const modal = bindings(card)
  const sequence = shortcutSequence<Action>(new Set(['next', 'previous']))
  return {
    reset: sequence.reset,
    match(event: Key, editing: boolean, model = false) {
      const action = sequence.match(
        optionLetter(event),
        !!event.isComposing,
        editing ? input : modal,
      )
      if (action || event.isComposing || event.defaultPrevented) return action
      // GPUI also handles raw keys on the card after bound actions have run.
      if (event.key === 'Escape') return 'dismiss'
      if (
        model &&
        event.key === 'Tab' &&
        event.altKey &&
        event.shiftKey &&
        !event.ctrlKey &&
        !event.metaKey
      )
        return 'backward'
      if (!editing) {
        if (event.key === 'ArrowDown') return 'next'
        if (event.key === 'ArrowUp') return 'previous'
        if (event.key === 'Enter') return event.repeat ? 'prefix' : 'confirm'
      }
      return null
    },
  }
}
