import { resolveShortcut, type ShortcutKey } from './composer-shortcuts'
import { optionLetter, shortcutSequence, type Binding } from './shortcut-sequence'

type CloseAction = 'confirm' | 'dismiss'

export function closeBindings(kind: 'app' | 'terminal', bytes?: ArrayBuffer) {
  const context = kind === 'app' ? 'AppCloseDialog' : 'TerminalCloseDialog'
  const bindings: Binding<CloseAction>[] = []
  for (const action of ['confirm', 'dismiss'] as const) {
    const command = 'dialog.' + kind + '_close.' + action
    const defaults = [action === 'confirm' ? 'enter' : 'escape']
    for (const keys of resolveShortcut(bytes, command, context, context, defaults))
      bindings.push({ action, keys })
  }
  return bindings
}

export function closeMatcher(bindings: ReturnType<typeof closeBindings>) {
  const sequence = shortcutSequence<CloseAction>()
  return {
    reset: sequence.reset,
    match(
      event: ShortcutKey & { code?: string; repeat?: boolean; defaultPrevented?: boolean },
      composing: boolean,
      cancelFocused: boolean,
    ) {
      const plain = !event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey
      const activation = event.key === 'Enter' || event.key === ' '
      if (composing || event.defaultPrevented || (activation && event.repeat)) {
        sequence.reset()
        return activation || event.key === 'Escape' ? 'prefix' : null
      }
      // The focused Cancel row owns plain activation even when Enter is
      // configured to confirm the dialog. Space activates either row natively.
      if (plain && activation && (cancelFocused || event.key === ' ')) {
        sequence.reset()
        return null
      }
      const action = sequence.match(optionLetter(event), false, bindings)
      // Block native click/dismiss fallbacks for replaced or unbound keys.
      return action ?? (event.key === 'Enter' || event.key === 'Escape' ? 'prefix' : null)
    },
  }
}
