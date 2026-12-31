import { fileShortcuts } from './file-shortcuts'
import { composerShortcuts, shortcutResolver, type ShortcutKey } from './composer-shortcuts'
import { optionLetter, shortcutSequence, type Binding } from './shortcut-sequence'
import { taskNavigationProfile } from './task-navigation-shortcuts'
import { isTerminalNavigation, terminalShortcuts, type TerminalShortcut } from './terminal-shortcuts'
import { transcriptFindBindings, type FindAction } from './transcript-find-shortcuts'

type FindKey = ShortcutKey & {
  code?: string
  repeat?: boolean
  isComposing?: boolean
  defaultPrevented?: boolean
}
type GridAction = TerminalShortcut | FindAction
type GridBinding = Binding<GridAction> & { dockedOnly?: boolean }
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
): GridBinding[] {
  // GPUI also binds New Task in DockedTerminal. A context-specific
  // replacement must never claim a standalone shell's key.
  const docked = shortcutResolver(bytes)('app.new_task', 'DockedTerminal', 'DockedTerminal', [
    'secondary',
    'n',
  ])
  return [
    ...commands,
    ...fileShortcuts(bytes).bindings,
    ...taskNavigationProfile(bytes).terminal.flatMap(({ action, keys }) =>
      isTerminalNavigation(action) ? [{ action, keys }] : [],
    ),
    ...composerShortcuts(bytes, 'Terminal').map((keys) => ({
      action: 'focusComposer' as const,
      keys,
      dockedOnly: true,
    })),
    ...docked.map((keys) => ({ action: 'newTask' as const, keys, dockedOnly: true })),
    ...findBindings(bytes, 'Terminal'),
  ]
}

export function terminalGridMatcher(bindings: GridBinding[]) {
  function scope(rows: GridBinding[]) {
    return {
      searching: rows,
      idle: rows.filter(({ action }) => action !== 'find-next' && action !== 'find-previous'),
    }
  }
  const standalone = scope(bindings.filter((row) => !row.dockedOnly))
  const dock = scope(bindings)
  const sequence = shortcutSequence<GridAction>(new Set(['find-next', 'find-previous']))
  return {
    reset: sequence.reset,
    match(event: FindKey, searching: boolean, docked = false) {
      const active = docked ? dock : standalone
      return sequence.match(
        optionLetter(event),
        !!event.isComposing,
        searching ? active.searching : active.idle,
      )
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
