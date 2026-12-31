import type { TurnDirection } from './transcript-turn-navigation'
import { shortcutResolver, type ShortcutKey } from './composer-shortcuts'
import { optionLetter, shortcutLabel, shortcutSequence, type Binding } from './shortcut-sequence'

export type TaskMovement = 'forward' | 'backward' | 'first' | 'last'
export type TaskAction = TurnDirection | 'latest-unseen' | 'park' | 'unread' | 'pin' | 'archive'
export type NavigationAction = 'back' | 'next' | `sidebar.${number}` | TaskAction
type Action = NavigationAction | TaskMovement | 'confirm' | 'cancel'
export type NavigationMode = 'history' | 'terminal' | 'workspace' | 'sidebar' | 'cycle' | 'switcher'

export function taskNavigationProfile(bytes?: ArrayBuffer) {
  const resolve = shortcutResolver(bytes)
  const cycle: Binding<Action>[] = []
  const modal: Binding<Action>[] = []
  const sidebar: Binding<Action>[] = []
  const history: Binding<Action>[] = []
  const tasks: Binding<Action>[] = []
  function add(
    rows: Binding<Action>[],
    action: Action,
    command: string,
    context: string | undefined,
    ...defaults: string[][]
  ) {
    for (const stroke of defaults) {
      for (const keys of resolve(command, context ?? 'Workspace', context, stroke)) {
        rows.push({ action, keys })
      }
    }
  }
  add(cycle, 'forward', 'switcher.task_forward', 'Workspace', ['ctrl', 'tab'])
  add(cycle, 'backward', 'switcher.task_backward', 'Workspace', ['ctrl', 'shift', 'tab'])
  add(
    modal,
    'cancel',
    'switcher.task_cancel',
    'Workspace',
    ['ctrl', 'escape'],
    ['ctrl', 'shift', 'escape'],
  )
  add(modal, 'forward', 'switcher.task_forward', 'TaskSwitcher', ['down'], ['right'])
  add(modal, 'backward', 'switcher.task_backward', 'TaskSwitcher', ['up'], ['left'])
  add(modal, 'first', 'switcher.task_first', 'TaskSwitcher', ['home'])
  add(modal, 'last', 'switcher.task_last', 'TaskSwitcher', ['end'])
  add(modal, 'confirm', 'switcher.task_confirm', 'TaskSwitcher', ['enter'])
  add(modal, 'cancel', 'switcher.task_cancel', 'TaskSwitcher', ['escape'])
  add(history, 'back', 'workspace.navigate_back', 'Workspace', ['secondary', '['])
  add(history, 'next', 'workspace.navigate_forward', 'Workspace', ['secondary', ']'])
  add(tasks, 'previous-turn', 'workspace.previous_turn', 'Workspace && !Terminal', [
    'secondary',
    'alt',
    'up',
  ])
  add(tasks, 'next-turn', 'workspace.next_turn', 'Workspace && !Terminal', [
    'secondary',
    'alt',
    'down',
  ])
  add(tasks, 'latest-unseen', 'workspace.latest_unseen', 'Workspace', ['secondary', 'd'])
  add(tasks, 'park', 'workspace.mark_unread_next', 'Workspace', ['secondary', 'shift', 'd'])
  add(tasks, 'unread', 'workspace.mark_unread', 'Workspace', ['secondary', 'alt', 'u'])
  add(tasks, 'pin', 'workspace.pin_task', 'Workspace', ['secondary', 'alt', 'p'])
  add(tasks, 'archive', 'workspace.archive_task', 'Workspace', ['secondary', 'shift', 'a'])
  for (let i = 1; i <= 9; i++)
    add(sidebar, `sidebar.${i}`, `sidebar.task.${i}`, undefined, ['secondary', String(i)])

  // Control stays held while the switcher is open. Keep bare navigation
  // keys usable, but leave Escape to the explicit Workspace cancellation rows.
  const explicit = new Set([...cycle, ...modal].map(({ keys }) => JSON.stringify(keys[0])))
  const held = modal.flatMap(({ action, keys }) => {
    const [key] = keys
    if (
      keys.length !== 1 ||
      !key ||
      key.platform ||
      key.control ||
      key.alt ||
      key.shift ||
      !['up', 'down', 'left', 'right', 'home', 'end', 'enter'].includes(key.key)
    )
      return []
    return [false, true]
      .map((shift) => ({ ...key, control: true, shift }))
      .filter((stroke) => !explicit.has(JSON.stringify(stroke)))
      .map((stroke) => ({ action, keys: [stroke] }))
  })
  const workspace = [...cycle, ...sidebar, ...history, ...tasks]
  return {
    cycle,
    history,
    switcher: [...cycle, ...modal, ...held],
    sidebar: [...cycle, ...sidebar],
    workspace,
    terminal: workspace.filter(
      ({ action }) => action !== 'previous-turn' && action !== 'next-turn' && action !== 'pin',
    ),
  }
}

export function nextUnreadShortcut(profile: ReturnType<typeof taskNavigationProfile>) {
  const keys = profile.workspace.findLast(binding => binding.action === 'latest-unseen')?.keys
  return keys && shortcutLabel(keys)
}

export function taskNavigationMatcher(profile: ReturnType<typeof taskNavigationProfile>) {
  const sequence = shortcutSequence<Action>(
    new Set(['forward', 'backward', 'previous-turn', 'next-turn']),
  )
  return {
    reset: sequence.reset,
    match(
      event: ShortcutKey & {
        code?: string
        repeat?: boolean
        defaultPrevented?: boolean
        isComposing?: boolean
      },
      mode: NavigationMode,
      now = Date.now(),
    ) {
      return sequence.match(optionLetter(event), !!event.isComposing, profile[mode], now)
    },
  }
}

export function isTaskAction(action: Action | 'prefix'): action is TaskAction {
  return (
    action === 'previous-turn' ||
    action === 'next-turn' ||
    action === 'latest-unseen' ||
    action === 'park' ||
    action === 'unread' ||
    action === 'pin' ||
    action === 'archive'
  )
}

export function navigationAction(action: Action | 'prefix'): action is NavigationAction {
  return (
    isTaskAction(action) || action === 'back' || action === 'next' || action.startsWith('sidebar.')
  )
}

export function releasesTaskSwitch(event: Pick<KeyboardEvent, 'ctrlKey' | 'key'>) {
  return !event.ctrlKey && ['Control', 'Meta', 'Alt', 'Shift'].includes(event.key)
}
