import { resolveShortcut, type ShortcutKey } from './composer-shortcuts'
import { shortcutSequence, type Binding } from './shortcut-sequence'

export type TerminalShortcut = 'new' | 'cycle' | 'focus' | 'split' | 'split-down'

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
  return bindings
}

export function terminalShortcutMatcher(bindings: ReturnType<typeof terminalShortcuts>) {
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
    ) {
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
          bindings,
        )
      }
      return sequence.match(event, event.isComposing, bindings)
    },
  }
}
