import { shortcutResolver, type ShortcutKey } from './composer-shortcuts'
import { optionLetter, shortcutSequence, type Binding } from './shortcut-sequence'

const movement = ['next', 'previous', 'first', 'last', 'page_up', 'page_down'] as const
type Action = (typeof movement)[number] | 'confirm' | 'keep' | 'dismiss' | 'sync'

export function paletteShortcuts(surface: 'CommandPalette' | 'SyncBranch', bytes?: ArrayBuffer) {
  const resolve = shortcutResolver(bytes)
  const bindings: Binding<Action>[] = []
  const input = surface + ' > TextInput'
  function add(action: Action, command: string, defaults: string[] | string[][], context = input) {
    for (const keys of resolve(command, context, context, defaults)) bindings.push({ action, keys })
  }
  add('next', 'palette.select_next', [['down'], ['ctrl', 'n'], ['tab']])
  add('previous', 'palette.select_previous', [['up'], ['ctrl', 'p'], ['shift', 'tab']])
  add('first', 'palette.select_first', ['home'])
  add('last', 'palette.select_last', ['end'])
  add('page_up', 'palette.select_page_up', ['pageup'])
  add('page_down', 'palette.select_page_down', ['pagedown'])
  add('confirm', 'palette.confirm', ['enter'])
  if (surface === 'CommandPalette') add('keep', 'palette.confirm_keep_open', ['shift', 'enter'])
  add('dismiss', 'palette.dismiss', ['escape'], surface)
  add('sync', 'app.sync_branch', [], '')
  const sequence = shortcutSequence<Action>(new Set(movement))
  return {
    reset: sequence.reset,
    match(
      event: ShortcutKey & { code?: string; repeat?: boolean; defaultPrevented?: boolean },
      composing: boolean,
      index: number,
      count: number,
      elapsedMs = Infinity,
    ) {
      const action = sequence.match(optionLetter(event), composing, bindings)
      if (action === null || action === 'dismiss' || action === 'sync') return action
      if (!count || action === 'prefix') return 'consume'
      // A quick Enter after opening the palette belongs to terminal scrollback.
      if (action === 'confirm' && event.key === 'Enter' && elapsedMs < 250) return 'consume'
      const last = count - 1
      const current = Math.min(last, Math.max(0, index))
      switch (action) {
        case 'first':
          return 0
        case 'last':
          return last
        case 'page_up':
          return Math.max(0, current - 7)
        case 'page_down':
          return Math.min(last, current + 7)
        case 'previous':
          return (current + count - 1) % count
        case 'next':
          return (current + 1) % count
        default:
          return action
      }
    },
  }
}
