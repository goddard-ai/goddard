import { isTerminalPicker, type TerminalPicker } from './terminal-picker'
import { fontActions, fontCommands, isFontAction, type FontAction } from './desktop-font'
import { shortcutResolver, type ShortcutKey } from './composer-shortcuts'
import { optionLetter, shortcutLabel, shortcutSequence, type Binding } from './shortcut-sequence'
import type { TaskMovement } from './task-navigation-shortcuts'

export const terminalSwitchActions = {
  'switch-forward': 'forward',
  'switch-backward': 'backward',
  'switch-first': 'first',
  'switch-last': 'last',
  'switch-confirm': 'confirm',
  'switch-cancel': 'cancel',
} as const satisfies Record<string, TaskMovement | 'confirm' | 'cancel'>

type TerminalSwitchAction = keyof typeof terminalSwitchActions

export function isTerminalSwitch(action: unknown): action is TerminalSwitchAction {
  return typeof action === 'string' && Object.hasOwn(terminalSwitchActions, action)
}

export type TerminalNavigation =
  'back' | 'next' | 'latest-unseen' | 'park' | 'unread' | 'archive' | `sidebar.${number}`

export function isTerminalNavigation(action: unknown): action is TerminalNavigation {
  return (
    action === 'back' ||
    action === 'next' ||
    action === 'latest-unseen' ||
    action === 'park' ||
    action === 'unread' ||
    action === 'archive' ||
    (typeof action === 'string' && /^sidebar\.[1-9]$/.test(action))
  )
}

export type TerminalAccess =
  | 'access-cycle'
  | 'access-open'
  | 'environment-open'
  | 'access-release'
  | 'access-cancel'
  | 'access-up'
  | 'access-down'

export function isTerminalAccess(action: unknown): action is TerminalAccess {
  return (
    action === 'access-cycle' ||
    action === 'access-open' ||
    action === 'environment-open' ||
    action === 'access-release' ||
    action === 'access-cancel' ||
    action === 'access-up' ||
    action === 'access-down'
  )
}

export type WorkspaceShortcut =
  | TerminalAccess
  | TerminalPicker
  | TerminalSwitchAction
  | TerminalNavigation
  | 'modelPicker'
  | 'usage'
  | 'focusComposer'
  | 'newTask'
  | 'newTaskIn'
  | 'newProject'
  | 'fps'
  | 'settings'
  | 'save'
  | 'toggleAutomations'
  | 'toggleProjects'
  | 'viewIssue'
  | 'viewRestored'
  | 'inbox'
  | 'sync-branch'
  | 'run-script'
  | 'sidebar'
  | 'right'
  | 'git'
  | 'copy-directory'

export function isWorkspaceShortcut(action: unknown): action is WorkspaceShortcut {
  return (
    isTerminalPicker(action) ||
    isTerminalAccess(action) ||
    isTerminalSwitch(action) ||
    isTerminalNavigation(action) ||
    action === 'modelPicker' ||
    action === 'usage' ||
    action === 'focusComposer' ||
    action === 'newTask' ||
    action === 'newTaskIn' ||
    action === 'newProject' ||
    action === 'fps' ||
    action === 'settings' ||
    action === 'save' ||
    action === 'toggleAutomations' ||
    action === 'toggleProjects' ||
    action === 'viewIssue' ||
    action === 'viewRestored' ||
    action === 'inbox' ||
    action === 'sync-branch' ||
    action === 'run-script' ||
    action === 'sidebar' ||
    action === 'right' ||
    action === 'copy-directory' ||
    action === 'git'
  )
}

export type ServerShortcut = 'openServer' | 'openServerTab'

export type TerminalShortcut =
  | ServerShortcut
  | WorkspaceShortcut
  | FontAction
  | 'close'
  | 'finder'
  | 'palette'
  | 'new'
  | 'cycle'
  | 'focus'
  | 'split'
  | 'split-down'
  | 'maximize'

export function terminalShortcuts(bytes?: ArrayBuffer) {
  const bindings: Binding<TerminalShortcut>[] = []
  const resolve = shortcutResolver(bytes)
  function add(action: TerminalShortcut, command: string, keys: string[], context?: string) {
    for (const sequence of resolve(command, context, context ?? '', keys))
      bindings.push({ action, keys: sequence })
  }
  const fontDefaults: Partial<Record<FontAction, string[][]>> = {
    increase: [
      ['secondary', '='],
      ['secondary', 'shift', '='],
    ],
    decrease: [['secondary', '-']],
    reset: [['secondary', '0']],
  }
  for (const action of fontActions) {
    const defaults = fontDefaults[action] ?? []
    const context = defaults.length ? '!Browser' : ''
    for (const keys of resolve(fontCommands[action], context, context, defaults))
      bindings.push({ action, keys })
  }
  // These commands must also work while a WebKit PTY owns keyboard focus.
  add('close', 'app.close_window', ['secondary', 'w'])
  add('inbox', 'app.inbox_page', ['secondary', 'shift', 'i'])
  add('sync-branch', 'app.sync_branch', [])
  add('save', 'app.save_file', ['secondary', 's'])
  add('run-script', 'app.run_script', ['secondary', 'r'])
  add('fps', 'app.fps_counter', ['secondary', 'alt', 'shift', 'f'])
  add('settings', 'app.open_settings', ['secondary', ','])
  add('palette', 'app.command_palette', ['secondary', 'k'])
  add('finder', 'app.file_finder', ['secondary', 'p'])
  add('sidebar', 'app.toggle_sidebar', ['secondary', 'b'])
  add('right', 'app.toggle_right_panel', ['secondary', 'alt', 'b'])
  add('git', 'app.toggle_git_panel', ['secondary', 'alt', 'g'])
  add('copy-directory', 'workspace.copy_workdir', ['secondary', 'shift', 'c'], 'Workspace')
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
  add('toggleAutomations', 'app.automations_page', ['secondary', 'alt', 'shift', 'u'])
  add('toggleProjects', 'app.projects_page', ['secondary', 'shift', 'p'])
  add('openServer', 'app.open_localhost', ['secondary', 'alt', 'o'])
  add('openServerTab', 'app.open_localhost_tab', ['secondary', 'alt', 'shift', 'o'])
  add('viewRestored', 'app.view_unarchived_task', ['secondary', 'alt', 'o'])
  add('viewIssue', 'app.open_created_issue', ['secondary', 'alt', 'i'])
  return bindings
}

export type ShortcutAvailability = { automations?: boolean; inbox: boolean; projects: boolean; issue: boolean; restored?: boolean; server?: boolean }

export function availableBindings<T extends Binding<string>>(
  bindings: T[],
  scope: ShortcutAvailability,
) {
  // GPUI lets View now shadow the same localhost sequence while the
  // restore notice is visible. Independently remapped keys remain usable.
  const restored = scope.restored && scope.server
    ? new Set(bindings.filter(row => row.action === 'viewRestored').map(row => JSON.stringify(row.keys)))
    : undefined
  return bindings.filter(({ action, keys }) => {
    if (action === 'openServer') return scope.server && !restored?.has(JSON.stringify(keys))
    if (action === 'openServerTab') return scope.server
    if (action === 'viewRestored') return scope.restored
    if (action === 'inbox') return scope.inbox
    if (action === 'toggleAutomations') return scope.automations
    if (action === 'toggleProjects') return scope.projects
    if (action === 'viewIssue') return scope.issue
    return true
  })
}

export function workspaceShortcutHint(
  bindings: Binding<TerminalShortcut>[] | undefined,
  action: WorkspaceShortcut | ServerShortcut,
) {
  const keys = bindings?.findLast((binding) => binding.action === action)?.keys
  if (!keys) return undefined
  // Preserve the existing order of the modifiers in the panel controls.
  const hint = shortcutLabel(keys).replaceAll('⌥⌘', '⌘⌥')
  return action === 'openServerTab' ? hint.replaceAll('⌥⇧⌘', '⌘⌥⇧') : hint
}

type WorkspaceGitAction = 'push-base' | 'land-changes'

export function workspaceGitBindings(bytes?: ArrayBuffer): Binding<WorkspaceGitAction>[] {
  const scope = 'Workspace && !StandaloneTerminal && !(RightPanel > Terminal)'
  const resolve = shortcutResolver(bytes)
  const push = resolve('workspace.push_base', scope, scope, ['secondary', 'shift', 'enter'])
  const land = resolve('git.land_changes', 'Workspace', '', [])
  return [
    ...push.map((keys) => ({ action: 'push-base' as const, keys })),
    ...land.map((keys) => ({ action: 'land-changes' as const, keys })),
  ]
}

function shortcutScopes(
  bindings: ReturnType<typeof terminalShortcuts>,
  git: Binding<WorkspaceGitAction>[],
) {
  // The same chord belongs to Push Base outside the terminal.
  const workspace = [...bindings.filter(({ action }) => action !== 'maximize'), ...git]
  const fonts = bindings.filter(({ action }) => isFontAction(action))
  const palette = bindings.filter(
    ({ action }) => action === 'palette' || action === 'finder' || isFontAction(action),
  )
  const finder = palette.filter(({ action }) => action !== 'palette')
  return { workspace, fonts, palette, finder }
}

export function terminalShortcutMatcher(
  bindings: ReturnType<typeof terminalShortcuts>,
  git: Binding<WorkspaceGitAction>[] = [],
) {
  let scopes = shortcutScopes(bindings, git)
  const sequence = shortcutSequence<TerminalShortcut | WorkspaceGitAction>(new Set(fontActions))
  return {
    get bindings() {
      return bindings
    },
    updateBindings(next: ReturnType<typeof terminalShortcuts>) {
      const updated = shortcutScopes(next, git)
      sequence.rebind(bindings, next)
      for (const scope of ['workspace', 'fonts', 'palette', 'finder'] as const)
        sequence.rebind(scopes[scope], updated[scope])
      scopes = updated
      bindings = next
    },
    reset: sequence.reset,
    match(
      event: ShortcutKey & {
        code: string
        repeat: boolean
        defaultPrevented: boolean
        isComposing: boolean
      },
      inTerminal: boolean,
      overlay?: 'palette' | 'finder' | 'fonts',
    ) {
      const { workspace, fonts, palette, finder } = scopes
      const active =
        overlay === 'fonts'
          ? fonts
          : overlay === 'finder'
            ? finder
            : overlay === 'palette'
              ? palette
              : inTerminal
                ? bindings
                : workspace
      return sequence.match(optionLetter(event), event.isComposing, active)
    },
  }
}
