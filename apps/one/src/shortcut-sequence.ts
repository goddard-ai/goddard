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

export { optionLetter } from './composer-shortcuts'

export function shortcutSequence<Action extends string>(repeatable?: ReadonlySet<Action>) {
  let pending: Binding<Action>[] = []
  let offset = 0
  let expires = 0
  let previous: Binding<Action>[] | undefined
  function reset() {
    pending = []
    offset = 0
    expires = 0
  }
  return {
    reset,
    // Only an explicit refresh of the same context may carry a chord forward.
    // Never add commands that weren't candidates when the user started typing.
    rebind(before: Binding<Action>[], after: Binding<Action>[]) {
      if (previous !== before) return
      previous = after
      pending = pending.filter(({ action, keys }) =>
        after.some((row) => row.action === action && row.keys === keys),
      )
      if (!pending.length) reset()
    },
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
      let next = pending.filter(({ keys }) => matchesStroke(keys[offset]!, event))
      const consumed = next.length ? offset + 1 : 1
      if (!next.length) next = active.filter(({ keys }) => matchesStroke(keys[0]!, event))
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
      const complete = next.filter((binding) => binding.keys.length === consumed)
      // Never choose a mutation on behalf of a conflicting profile.
      if (complete.length) {
        if (new Set(next.map((binding) => binding.action)).size !== 1) return 'prefix'
        return complete[0]!.action
      }
      pending = next
      offset = consumed
      expires = now + 1000
      return 'prefix'
    },
  }
}
