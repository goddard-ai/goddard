import { pickerShortcuts, type PickerKind, type TerminalPicker } from './terminal-picker'
import { fontActions } from './desktop-font'
import { terminalDockBindings, type DockAction } from './terminal-dock-shortcuts'
import { fileShortcuts, usageShortcuts } from './file-shortcuts'
import {
  accessShortcuts,
  composerShortcuts,
  modelPickerShortcuts,
  shortcutResolver,
  type ShortcutKey,
} from './composer-shortcuts'
import { optionLetter, shortcutSequence, type Binding } from './shortcut-sequence'
import { releasesTaskSwitch, taskNavigationProfile } from './task-navigation-shortcuts'
import {
  isTerminalSwitch,
  isTerminalNavigation,
  terminalShortcuts,
  type TerminalShortcut,
} from './terminal-shortcuts'
import { transcriptFindBindings, type FindAction } from './transcript-find-shortcuts'

type FindKey = ShortcutKey & {
  code?: string
  repeat?: boolean
  isComposing?: boolean
  defaultPrevented?: boolean
}
type GridAction = TerminalShortcut | FindAction | DockAction
type GridBinding = Binding<GridAction> & {
  dockedOnly?: boolean
  floatingOnly?: boolean
  switcherOnly?: boolean
}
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
  const navigation = taskNavigationProfile(bytes)
  const access = accessShortcuts(bytes, 'Terminal')
  return [
    ...commands,
    ...(['branch', 'workspace'] as const).flatMap(kind =>
      pickerShortcuts(bytes, kind, 'Terminal').map(keys => ({
        keys, action: `${kind}-open` as const, dockedOnly: true,
      })),
    ),
    ...terminalDockBindings(bytes).map((row) => ({ ...row, dockedOnly: true, floatingOnly: true })),
    ...fileShortcuts(bytes).bindings,
    ...navigation.terminal.flatMap(({ action, keys }) =>
      isTerminalNavigation(action) ? [{ action, keys }] : [],
    ),
    ...navigation.switcher.flatMap((row) => {
      const { action, keys } = row
      const shortcut = `switch-${action}`
      return isTerminalSwitch(shortcut)
        ? [{ action: shortcut, keys, switcherOnly: !navigation.cycle.includes(row) }]
        : []
    }),
    ...access.controls.map((keys) => ({ action: 'access-open' as const, keys, dockedOnly: true })),
    ...access.environment.map((keys) => ({
      action: 'environment-open' as const,
      keys,
      dockedOnly: true,
    })),
    ...modelPickerShortcuts(bytes, 'Terminal').map((keys) => ({
      action: 'modelPicker' as const,
      keys,
      dockedOnly: true,
    })),
    ...usageShortcuts(bytes, 'Terminal').bindings.map((binding) => ({
      ...binding,
      dockedOnly: true,
    })),
    ...composerShortcuts(bytes, 'Terminal').map((keys) => ({
      action: 'focusComposer' as const,
      keys,
      dockedOnly: true,
    })),
    ...docked.map((keys) => ({ action: 'newTask' as const, keys, dockedOnly: true })),
    ...findBindings(bytes, 'Terminal'),
  ]
}

function gridScopes(bindings: GridBinding[]) {
  function scope(rows: GridBinding[]) {
    return {
      searching: rows,
      idle: rows.filter(({ action }) => action !== 'find-next' && action !== 'find-previous'),
    }
  }
  const grid = bindings.filter((row) => !row.switcherOnly)
  const standalone = scope(grid.filter((row) => !row.dockedOnly))
  // In a floating terminal the global close action also owns just the focused pane.
  const dock = scope(
    grid.map((row) => (row.action === 'close' ? { ...row, action: 'close-docked' as const } : row)),
  )
  const side = scope(grid.filter((row) => !row.floatingOnly))
  const modal = bindings.filter((row) => isTerminalSwitch(row.action))
  return { standalone, dock, side, modal }
}

export function terminalGridMatcher(bindings: GridBinding[]) {
  let scopes = gridScopes(bindings)
  const sequence = shortcutSequence<GridAction>(
    new Set<GridAction>([
      ...fontActions,
      'find-next',
      'find-previous',
      'switch-forward',
      'switch-backward',
    ]),
  )
  // A fast Control release or another Tab can precede native overlay focus.
  // Once WebKit loses focus the desktop switcher owns subsequent input.
  let switching = false
  let cyclingAccess = false
  let picker: PickerKind | null = null
  function reset() {
    switching = false
    picker = null
    cyclingAccess = false
    sequence.reset()
  }
  return {
    reset,
    // Availability changes (for example a newly detected localhost server)
    // must not discard an overlay waiting for its modifier release.
    updateBindings(next: GridBinding[]) {
      if (bindings.length === next.length && bindings.every((row, i) => row === next[i])) return
      const updated = gridScopes(next)
      for (const kind of ['standalone', 'dock', 'side'] as const) {
        sequence.rebind(scopes[kind].idle, updated[kind].idle)
        sequence.rebind(scopes[kind].searching, updated[kind].searching)
      }
      sequence.rebind(scopes.modal, updated.modal)
      bindings = next
      scopes = updated
    },
    switching: () => switching || cyclingAccess || !!picker,
    releasePicker(event: Pick<KeyboardEvent, 'key' | 'metaKey' | 'altKey'>): TerminalPicker | null {
      if (!picker || (event.key !== 'Meta' && event.key !== 'Alt') || (event.metaKey && event.altKey)) return null
      const kind = picker
      reset()
      return `${kind}-release`
    },
    releaseAccess(event: Pick<KeyboardEvent, 'key' | 'metaKey'>) {
      if (!cyclingAccess || event.metaKey || event.key !== 'Meta') return false
      reset()
      return true
    },
    release(event: Pick<KeyboardEvent, 'key' | 'ctrlKey'>) {
      if (!switching || !releasesTaskSwitch(event)) return false
      reset()
      return true
    },
    match(event: FindKey, searching: boolean, docked = false, floating = docked) {
      if (picker) {
        if (!docked || event.isComposing || event.defaultPrevented) {
          const kind = picker
          reset()
          return `${kind}-cancel` as const
        }
        if (event.key === 'ArrowUp') return `${picker}-up` as const
        if (event.key === 'ArrowDown') return `${picker}-down` as const
        if (event.key === 'Enter' && event.repeat) return 'prefix'
        if (event.key === 'Escape' || event.key === 'Enter') {
          const kind = picker
          reset()
          return `${kind}-${event.key === 'Escape' ? 'cancel' : 'confirm'}` as const
        }
      }
      if (switching) {
        const action = sequence.match(optionLetter(event), !!event.isComposing, scopes.modal)
        if (action === 'switch-confirm' || action === 'switch-cancel') reset()
        return action ?? 'prefix'
      }
      if (cyclingAccess && !event.isComposing) {
        if (event.key === 'ArrowUp') return 'access-up'
        if (event.key === 'ArrowDown') return 'access-down'
        if (event.key === 'Escape' || event.key === 'Enter') {
          reset()
          return event.key === 'Escape' ? 'access-cancel' : 'access-release'
        }
      }
      const active = !docked ? scopes.standalone : floating ? scopes.dock : scopes.side
      const action = sequence.match(
        event.code === 'Period' && event.key === '>'
          ? {
              key: '.',
              metaKey: event.metaKey,
              ctrlKey: event.ctrlKey,
              altKey: event.altKey,
              shiftKey: event.shiftKey,
              repeat: event.repeat,
              defaultPrevented: event.defaultPrevented,
            }
          : optionLetter(event),
        !!event.isComposing,
        searching ? active.searching : active.idle,
      )
      if (!cyclingAccess && (action === 'branch-open' || action === 'workspace-open')) {
        const kind = action === 'branch-open' ? 'branch' : 'workspace'
        if (picker && picker !== kind) return 'prefix'
        if (event.metaKey && event.altKey) {
          picker = kind
          return `${kind}-cycle` as const
        }
      }
      if (picker) return 'prefix'
      if (action === 'access-open' && event.metaKey) {
        cyclingAccess = true
        return 'access-cycle'
      }
      if (cyclingAccess) {
        if (action !== 'environment-open') return 'prefix'
        reset()
      }
      // Bare remaps have no modifier release to end a handoff if there are
      // no switchable tasks. Let the native overlay own those immediately.
      if (action === 'switch-forward' || action === 'switch-backward')
        switching = event.ctrlKey || event.altKey || event.metaKey || event.shiftKey
      return action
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
