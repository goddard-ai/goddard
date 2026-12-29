import { shortcutResolver, type ShortcutKey } from './composer-shortcuts'
import { optionLetter, shortcutSequence, type Binding } from './shortcut-sequence'
import { terminalShortcuts, type TerminalShortcut } from './terminal-shortcuts'
import { transcriptFindBindings, type FindAction } from './transcript-find-shortcuts'

type FindKey = ShortcutKey & {
  code?: string
  repeat?: boolean
  isComposing?: boolean
  defaultPrevented?: boolean
}
type GridAction = TerminalShortcut | FindAction
type BarAction = FindAction | 'close'

function findBindings(bytes: ArrayBuffer | undefined, context: string) {
  const resolve = shortcutResolver(bytes)
  const bindings = transcriptFindBindings(bytes)
  for (const keys of resolve('find.open', context, context, ['secondary', 'f']))
    bindings.push({ action: 'find', keys })
  return bindings
}

// Only serialize commands the WebKit grid can handle. Input-field Enter and
// Escape must stay available to the PTY even while a search is visible.
export function terminalGridBindings(
  bytes?: ArrayBuffer,
  commands = terminalShortcuts(bytes),
): Binding<GridAction>[] {
  return [...commands, ...findBindings(bytes, 'Terminal')]
}

export function terminalGridMatcher(bindings: Binding<GridAction>[]) {
  const idle = bindings.filter(({ action }) => action !== 'find-next' && action !== 'find-previous')
  const sequence = shortcutSequence<GridAction>(new Set(['find-next', 'find-previous']))
  return {
    reset: sequence.reset,
    match(event: FindKey, searching: boolean) {
      return sequence.match(optionLetter(event), !!event.isComposing, searching ? bindings : idle)
    },
  }
}

export function terminalFindMatcher(bytes?: ArrayBuffer) {
  const resolve = shortcutResolver(bytes)
  const context = 'TerminalFind > TextInput'
  function bind(
    action: BarAction,
    command: string,
    scope: string,
    ...stroke: string[]
  ): Binding<BarAction>[] {
    return resolve(command, scope, scope, stroke).map((keys) => ({ action, keys }))
  }
  const buttons = [
    ...transcriptFindBindings(bytes),
    ...bind('close', 'find.close', 'TerminalFind', 'escape'),
  ]
  const input = [
    ...findBindings(bytes, context),
    ...bind('close', 'find.close', context, 'escape'),
    ...bind('find-next', 'find.next', context, 'enter'),
    ...bind('find-previous', 'find.previous', context, 'shift', 'enter'),
  ]
  const sequence = shortcutSequence<BarAction>(new Set(['find-next', 'find-previous']))
  return {
    reset: sequence.reset,
    match(event: FindKey, editing: boolean) {
      return sequence.match(optionLetter(event), !!event.isComposing, editing ? input : buttons)
    },
  }
}
