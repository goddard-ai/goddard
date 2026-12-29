import { shortcutResolver, type ShortcutKey } from './composer-shortcuts'
import { optionLetter, shortcutSequence, type Binding } from './shortcut-sequence'

export type FindAction = 'find' | 'find-next' | 'find-previous'

export function transcriptFindBindings(bytes?: ArrayBuffer) {
  const bindings: Binding<FindAction>[] = []
  const resolve = shortcutResolver(bytes)
  function add(action: FindAction, command: string, stroke: string[]) {
    for (const keys of resolve(command, 'Workspace', 'Workspace', stroke))
      bindings.push({ action, keys })
  }
  add('find', 'find.open', ['secondary', 'f'])
  add('find-next', 'find.next', ['secondary', 'g'])
  add('find-previous', 'find.previous', ['secondary', 'shift', 'g'])
  return bindings
}

export function transcriptFindShortcuts(bytes?: ArrayBuffer) {
  const bindings = transcriptFindBindings(bytes)
  const closed = bindings.filter(({ action }) => action === 'find')
  const sequence = shortcutSequence<FindAction>(new Set(['find-next', 'find-previous']))
  return {
    reset: sequence.reset,
    match(
      event: ShortcutKey & {
        code?: string
        repeat?: boolean
        defaultPrevented?: boolean
        isComposing?: boolean
      },
      searching: boolean,
    ) {
      return sequence.match(optionLetter(event), !!event.isComposing, searching ? bindings : closed)
    },
  }
}
