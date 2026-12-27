import { matchesStroke, type ShortcutKey, type Stroke } from './composer-shortcuts'

export type Binding<Action> = { action: Action; keys: Stroke[] }

export function shortcutLabel(keys: Stroke[]) {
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

// macOS Option can produce a dead key or a symbol such as π instead of P.
// Read modifier fields explicitly because native KeyboardEvent fields aren't enumerable.
export function optionLetter(
  event: ShortcutKey & {
    code?: string
    repeat?: boolean
    defaultPrevented?: boolean
  },
) {
  if (!event.altKey || !event.code || !/^Key[A-Z]$/.test(event.code)) return event
  return {
    key: event.code.slice(3),
    metaKey: event.metaKey,
    ctrlKey: event.ctrlKey,
    altKey: true,
    shiftKey: event.shiftKey,
    repeat: event.repeat,
    defaultPrevented: event.defaultPrevented,
    getModifierState: event.getModifierState?.bind(event),
  }
}

export function shortcutSequence<Action extends string>(repeatable?: ReadonlySet<Action>) {
  let pending: Binding<Action>[] = []
  let expires = 0
  let previous: Binding<Action>[] | undefined
  function reset() {
    pending = []
    expires = 0
  }
  return {
    reset,
    match(
      event: ShortcutKey & { repeat?: boolean; defaultPrevented?: boolean },
      composing: boolean,
      active: Binding<Action>[],
      now = Date.now(),
    ): Action | 'prefix' | null {
      if (composing || event.defaultPrevented) {
        reset()
        return null
      }
      if (['Control', 'Shift', 'Meta', 'Alt'].includes(event.key)) return null
      if (active !== previous || now >= expires) reset()
      previous = active
      const matches = ({ keys }: Binding<Action>) => matchesStroke(keys[0]!, event)
      let next = pending.filter(matches)
      if (!next.length) next = active.filter(matches)
      if (event.repeat) {
        if (!next.length) return null
        const action = next[0]!.action
        return !pending.length &&
          repeatable?.has(action) &&
          next.every((binding) => binding.keys.length === 1 && binding.action === action)
          ? action
          : 'prefix'
      }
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
