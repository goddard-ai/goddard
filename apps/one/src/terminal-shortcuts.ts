import { resolveShortcut, type ShortcutKey } from './composer-shortcuts'
import { shortcutSequence, type Binding } from './shortcut-sequence'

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

export function terminalShortcutMatcher(bindings: ReturnType<typeof terminalShortcuts>) {
  // The same chord belongs to Push Base outside the terminal.
  const workspace = bindings.filter(({ action }) => action !== 'maximize')
  const sequence = shortcutSequence<TerminalShortcut>()
  return {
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
      // Option can turn D into ∂ on macOS. The split binding uses the physical letter.
      if (event.altKey && /^Key[A-Z]$/.test(event.code)) {
        return sequence.match(
          {
            key: event.code.slice(3),
            metaKey: event.metaKey,
            ctrlKey: event.ctrlKey,
            altKey: true,
            shiftKey: event.shiftKey,
            repeat: event.repeat,
            defaultPrevented: event.defaultPrevented,
            getModifierState: event.getModifierState?.bind(event),
          },
          event.isComposing,
          active,
        )
      }
      return sequence.match(event, event.isComposing, active)
    },
  }
}
