import { resolveShortcut, type ShortcutKey } from './composer-shortcuts'
import { optionLetter, shortcutSequence, type Binding } from './shortcut-sequence'

export type TerminalShortcut = 'new' | 'cycle' | 'focus' | 'split' | 'split-down' | 'maximize'

export function terminalShortcuts(bytes?: ArrayBuffer) {
  const bindings: Binding<TerminalShortcut>[] = []
  function add(action: TerminalShortcut, command: string, keys: string[], context?: string) {
    for (const sequence of resolveShortcut(bytes, command, context, context, keys))
      bindings.push({ action, keys: sequence })
  }
  add('new', 'terminal.new', ['secondary', 't'])
  add('cycle', 'workspace.toggle_terminals', ['secondary', 'shift', 't'])
  add('focus', 'workspace.focus_terminal', ['secondary', 'j'], '!BossChat')
  add('split', 'terminal.split', ['secondary', 'alt', 'd'])
  add('split-down', 'terminal.split_down', [])
  add(
    'maximize',
    'terminal.maximize_restore',
    ['secondary', 'shift', 'enter'],
    'StandaloneTerminal || (RightPanel > Terminal)',
  )
  return bindings
}

export function workspacePushBindings(bytes?: ArrayBuffer): Binding<'push-base'>[] {
  const scope = 'Workspace && !StandaloneTerminal && !(RightPanel > Terminal)'
  return resolveShortcut(bytes, 'workspace.push_base', scope, scope, [
    'secondary',
    'shift',
    'enter',
  ]).map((keys) => ({ action: 'push-base', keys }))
}

export function terminalShortcutMatcher(
  bindings: ReturnType<typeof terminalShortcuts>,
  push: Binding<'push-base'>[] = [],
) {
  // The same chord belongs to Push Base outside the terminal.
  const workspace = [...bindings.filter(({ action }) => action !== 'maximize'), ...push]
  const sequence = shortcutSequence<TerminalShortcut | 'push-base'>()
  return {
    bindings,
    reset: sequence.reset,
    match(
      event: ShortcutKey & {
        code: string
        repeat: boolean
        defaultPrevented: boolean
        isComposing: boolean
      },
      inTerminal: boolean,
    ) {
      const active = inTerminal ? bindings : workspace
      return sequence.match(optionLetter(event), event.isComposing, active)
    },
  }
}

type CloseAction = 'confirm' | 'dismiss'

export function terminalCloseBindings(bytes?: ArrayBuffer) {
  const context = 'TerminalCloseDialog'
  const bindings: Binding<CloseAction>[] = []
  for (const action of ['confirm', 'dismiss'] as const) {
    const command = 'dialog.terminal_close.' + action
    const defaults = [action === 'confirm' ? 'enter' : 'escape']
    for (const keys of resolveShortcut(bytes, command, context, context, defaults))
      bindings.push({ action, keys })
  }
  return bindings
}

export function terminalCloseMatcher(bindings: ReturnType<typeof terminalCloseBindings>) {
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
