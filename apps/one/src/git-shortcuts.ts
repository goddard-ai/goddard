import type { WakuClient } from '@waku/client'
import { watchGitOperation } from './git-operation'
import { optionLetter, shortcutLabel, shortcutSequence } from './shortcut-sequence'
import { resolveShortcut, type ShortcutKey, type Stroke } from './composer-shortcuts'

const catalog = {
  confirmArchive: ['dialog.archive.confirm', 'ArchiveDialog', ['enter']],
  dismissArchive: ['dialog.archive.dismiss', 'ArchiveDialog', ['escape']],
  retryPush: ['dialog.push_base.confirm', 'PushBaseDialog', ['enter']],
  dismissPush: ['dialog.push_base.dismiss', 'PushBaseDialog', ['escape']],
  commit: ['dialog.commit.confirm', 'CommitDialog', ['secondary', 'enter']],
  generate: ['dialog.commit.generate', 'CommitDialog', ['secondary', 'g']],
  dismiss: ['dialog.commit.dismiss', 'CommitDialog', ['escape']],
  primary: ['dialog.git.primary', 'GitPanel', ['secondary', 'enter']],
  confirmModal: ['dialog.git.confirm', 'GitPanelModal', ['enter']],
  dismissPanel: ['dialog.git.dismiss', 'GitPanel', ['escape']],
  dismissModal: ['dialog.git.dismiss', 'GitPanelModal', ['escape']],
  dismissInbox: ['inbox.dismiss', 'InboxPage', ['escape']],
  schedules: ['automations.tab.1', 'AutomationsPage', ['secondary', 'alt', '1']],
  runs: ['automations.tab.2', 'AutomationsPage', ['secondary', 'alt', '2']],
  issues: ['projects.tab.1', 'ProjectsPage', ['secondary', 'alt', '1']],
  pulls: ['projects.tab.2', 'ProjectsPage', ['secondary', 'alt', '2']],
  activity: ['projects.tab.3', 'ProjectsPage', ['secondary', 'alt', '3']],
  selectReview: ['projects.select_all', 'ProjectsPage', ['secondary', 'a']],
  review: ['projects.tab.4', 'ProjectsPage', []],
  filterProjects: ['projects.focus_filter', 'ProjectsPage', ['secondary', 'f']],
  dismissProjects: ['projects.dismiss_layer', 'ProjectsPage', ['escape']],
  selectRows: ['projects.select_all', 'GitSettingsPage', ['secondary', 'a']],
  focusFilter: ['projects.focus_filter', 'GitSettingsPage', ['secondary', 'f']],
  dismissSelection: ['projects.dismiss_layer', 'GitSettingsPage', ['escape']],
  search: ['git.search_commits', 'GitPanel', ['secondary', 'f']],
} as const

type Action = keyof typeof catalog
type Binding = { action: Action; keys: Stroke[] }
export type GitSurface = (typeof catalog)[Action][1]

export function gitShortcutProfile(surface: GitSurface, bytes?: ArrayBuffer) {
  function bindings(input: boolean) {
    const rows: Binding[] = []
    for (const action of Object.keys(catalog) as Action[]) {
      const [command, context, defaults] = catalog[action]
      if (context !== surface) continue
      const row =
        input && (action === 'primary' || action === 'generate' || action === 'commit')
          ? context + ' > TextInput'
          : context
      const sequences = resolveShortcut(
        bytes,
        command,
        input ? context + ' > TextInput' : context,
        row,
        [...defaults],
      )
      for (const keys of sequences) rows.push({ action, keys })
    }
    return rows
  }
  const message = bindings(true)
  const panel = bindings(false)
  return { message, panel }
}

export function gitShortcuts({ message, panel }: ReturnType<typeof gitShortcutProfile>) {
  const sequence = shortcutSequence<Action>()
  return {
    reset: sequence.reset,
    hint(action: Action) {
      const keys = message.findLast((binding) => binding.action === action)?.keys
      return keys && shortcutLabel(keys)
    },
    match(
      event: ShortcutKey & { code?: string; repeat?: boolean; defaultPrevented?: boolean },
      composing: boolean,
      input: boolean,
      now = Date.now(),
    ) {
      return sequence.match(optionLetter(event), composing, input ? message : panel, now)
    },
  }
}

export function gitControlKey(
  shortcuts: ReturnType<typeof gitShortcuts>,
  event: ShortcutKey & { code?: string; repeat?: boolean; defaultPrevented?: boolean },
  composing: boolean,
  button: boolean,
  input = false,
) {
  // Enter and Space activate the focused button, including Cancel.
  if (
    button &&
    (event.key === 'Enter' || event.key === ' ') &&
    !event.ctrlKey &&
    !event.metaKey &&
    !event.altKey &&
    !event.shiftKey
  ) {
    shortcuts.reset()
    return event.repeat ? 'prefix' : null
  }
  return shortcuts.match(event, composing, input)
}

export function gitFilterKey(
  shortcuts: ReturnType<typeof gitShortcuts>,
  event: ShortcutKey & { code?: string; repeat?: boolean; defaultPrevented?: boolean },
  composing: boolean,
  input: boolean,
  filtered: boolean,
) {
  const key = event.key.toLowerCase()
  const plain = !event.altKey && !event.shiftKey && !event.ctrlKey
  const command = plain && event.metaKey
  if (composing || event.defaultPrevented || (input && command && (key === 'a' || key === 'c'))) {
    shortcuts.reset()
    return null
  }
  if (input && filtered && plain && !event.metaKey && key === 'escape') {
    shortcuts.reset()
    return event.repeat ? 'prefix' : 'clearFilter'
  }
  return shortcuts.match(event, false, input)
}

export function gitSettingsKey(
  shortcuts: ReturnType<typeof gitShortcuts>,
  event: ShortcutKey & { code?: string; repeat?: boolean; defaultPrevented?: boolean },
  composing: boolean,
  input: boolean,
  filtered: boolean,
  selected: boolean,
) {
  const key = event.key.toLowerCase()
  const plain = !event.altKey && !event.shiftKey && !event.ctrlKey
  const command = plain && event.metaKey
  const action = gitFilterKey(shortcuts, event, composing, input, filtered)
  if (composing || event.defaultPrevented) return null
  if (action === 'dismissSelection' && !selected) return null
  if (action) return action
  if (!input && selected && command && key === 'c') return event.repeat ? 'prefix' : 'copy'
  return null
}

// A disconnect or another surface taking ownership can happen between
// keystrokes, even if React never renders the intermediate busy state.
export function watchGitShortcutScope(
  client: Pick<WakuClient, 'subscribeConnectionState'>,
  checkout: string,
  reset: () => void,
) {
  const disconnect = client.subscribeConnectionState(reset)
  const stop = watchGitOperation(checkout, reset)
  return () => {
    disconnect()
    stop()
    reset()
  }
}
