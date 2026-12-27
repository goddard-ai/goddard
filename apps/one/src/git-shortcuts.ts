import { matchesStroke, resolveShortcut, type ShortcutKey, type Stroke } from './composer-shortcuts'

const catalog = {
  commit: ['dialog.commit.confirm', 'CommitDialog', ['secondary', 'enter']],
  generate: ['dialog.commit.generate', 'CommitDialog', ['secondary', 'g']],
  dismiss: ['dialog.commit.dismiss', 'CommitDialog', ['escape']],
  primary: ['dialog.git.primary', 'GitPanel', ['secondary', 'enter']],
  confirmModal: ['dialog.git.confirm', 'GitPanelModal', ['enter']],
  dismissModal: ['dialog.git.dismiss', 'GitPanelModal', ['escape']],
  search: ['git.search_commits', 'GitPanel', ['secondary', 'f']],
} as const

type Action = keyof typeof catalog
type Binding = { action: Action; keys: Stroke[] }
export type GitSurface = (typeof catalog)[Action][1]

function label(keys: Stroke[]) {
  return keys
    .map((key) =>
      [
        key.function && 'fn',
        key.control && '⌃',
        key.alt && '⌥',
        key.shift && '⇧',
        key.platform && '⌘',
        key.key === 'enter' ? '↩' : key.key === 'escape' ? '⎋' : key.key.toUpperCase(),
      ]
        .filter(Boolean)
        .join(''),
    )
    .join(' ')
}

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
  let pending: Binding[] = []
  let expires = 0
  let previous: Binding[] | undefined
  function reset() {
    pending = []
    expires = 0
  }
  return {
    reset,
    hint(action: Action) {
      const keys = message.findLast((binding) => binding.action === action)?.keys
      return keys && label(keys)
    },
    match(
      event: ShortcutKey & { repeat?: boolean; defaultPrevented?: boolean },
      composing: boolean,
      input: boolean,
      now = Date.now(),
    ): Action | 'prefix' | null {
      if (composing || event.defaultPrevented) {
        reset()
        return null
      }
      if (['Control', 'Shift', 'Meta', 'Alt'].includes(event.key)) return null
      const active = input ? message : panel
      if (active !== previous || now >= expires) reset()
      previous = active
      const matches = ({ keys }: Binding) => matchesStroke(keys[0]!, event)
      let next = pending.filter(matches)
      if (!next.length) next = active.filter(matches)
      if (event.repeat) return next.length ? 'prefix' : null
      reset()
      if (!next.length) return null
      const complete = next.filter((binding) => binding.keys.length === 1)
      // Never choose a mutation on behalf of a conflicting profile.
      if (complete.length) {
        if (new Set(next.map((binding) => binding.action)).size !== 1) return 'prefix'
        return complete[0]!.action
      }
      pending = next.map(({ action, keys }) => ({ action, keys: keys.slice(1) }))
      expires = now + 1000
      return 'prefix'
    },
  }
}

export function gitModalKey(
  shortcuts: ReturnType<typeof gitShortcuts>,
  event: ShortcutKey & { repeat?: boolean; defaultPrevented?: boolean },
  composing: boolean,
  button: boolean,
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
  return shortcuts.match(event, composing, false)
}
