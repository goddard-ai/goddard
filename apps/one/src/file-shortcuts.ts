import { shortcutResolver } from './composer-shortcuts'
import { optionLetter, shortcutSequence, type Binding } from './shortcut-sequence'

export function fileShortcuts(bytes?: ArrayBuffer) {
  const resolve = shortcutResolver(bytes)
  const profile = {
    newTask: resolve('app.new_task', '', '', ['secondary', 'n']),
    newTaskIn: resolve('app.new_task_in', '', '', ['secondary', 'shift', 'n']),
    newProject: resolve('app.new_project', '', '', ['secondary', 'o']),
  }
  type Action = keyof typeof profile
  const bindings: Binding<Action>[] = []
  for (const action of Object.keys(profile) as Action[]) {
    for (const keys of profile[action]) bindings.push({ action, keys })
  }
  const sequence = shortcutSequence<Action>()
  return {
    profile,
    bindings,
    reset: sequence.reset,
    match(event: KeyboardEvent) {
      return sequence.match(optionLetter(event), event.isComposing, bindings)
    },
  }
}

export function usageShortcuts(bytes?: ArrayBuffer, context: '' | 'Terminal' = '') {
  const keys = shortcutResolver(bytes)('app.usage_panel', context, '', ['secondary', 'u'])
  const bindings = keys.map((keys) => ({ action: 'usage' as const, keys }))
  const sequence = shortcutSequence<'usage'>()
  return {
    bindings,
    shortcut: keys.at(-1),
    reset: sequence.reset,
    match(event: KeyboardEvent) {
      return sequence.match(optionLetter(event), event.isComposing, bindings)
    },
  }
}

// The draft picker cycles while the opening modifiers are held. Keep
// unmodified final strokes available to the picker's search field.
export function draftCycle(event: KeyboardEvent) {
  const { key, metaKey, ctrlKey, altKey, shiftKey } = optionLetter(event)
  const held = (next: KeyboardEvent) =>
    (metaKey || ctrlKey || altKey) &&
    (!metaKey || next.metaKey) &&
    (!ctrlKey || next.ctrlKey) &&
    (!altKey || next.altKey)
  return {
    held,
    direction(next: KeyboardEvent) {
      if (
        !(metaKey || ctrlKey || altKey) ||
        next.metaKey !== metaKey ||
        next.ctrlKey !== ctrlKey ||
        next.altKey !== altKey ||
        optionLetter(next).key.toLowerCase() !== key.toLowerCase()
      )
        return null
      return next.shiftKey === shiftKey ? 'forward' : 'reverse'
    },
  }
}
