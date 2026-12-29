import { shortcutResolver, type ShortcutKey } from './composer-shortcuts'
import { optionLetter, shortcutSequence, type Binding } from './shortcut-sequence'
import { transcriptFindBindings, type FindAction } from './transcript-find-shortcuts'

export type FileFindAction =
  FindAction | 'replace' | 'close' | 'case' | 'word' | 'regex' | 'replace-all' | 'replace-one'
type Surface = 'closed' | 'editor' | 'query' | 'replacement' | 'button'
type Key = ShortcutKey & {
  code?: string
  isComposing?: boolean
  defaultPrevented?: boolean
  repeat?: boolean
}

export function fileFindShortcuts(bytes?: ArrayBuffer) {
  const resolve = shortcutResolver(bytes)
  function bind(
    action: FileFindAction,
    command: string,
    context: string,
    ...stroke: string[]
  ): Binding<FileFindAction>[] {
    return resolve(command, context, context, stroke).map((keys) => ({ action, keys }))
  }
  const workspace = [
    ...transcriptFindBindings(bytes),
    ...bind('replace', 'find.open_replace', 'Workspace', 'secondary', 'alt', 'f'),
  ]
  const options = [
    ...bind('case', 'find.case_sensitive', 'FileEditorPane', 'secondary', 'alt', 'c'),
    ...bind('word', 'find.whole_word', 'FileEditorPane', 'secondary', 'alt', 'w'),
    ...bind('regex', 'find.regex', 'FileEditorPane', 'secondary', 'alt', 'r'),
  ]
  const bar = [
    ...workspace,
    ...options,
    ...bind('close', 'find.close', 'FindBar', 'escape'),
    ...bind('find-previous', 'find.previous', 'FindBar', 'shift', 'enter'),
    ...bind('replace-all', 'find.replace_all', 'FindBar', 'secondary', 'alt', 'enter'),
  ]
  const profiles = {
    closed: workspace.filter(({ action }) => action === 'find' || action === 'replace'),
    editor: [...workspace, ...options, ...bind('close', 'find.close', 'FileEditorPane', 'escape')],
    query: [...bar, ...bind('find-next', 'find.next', 'FindBar', 'enter')],
    replacement: bar,
    button: bar,
  }
  const sequence = shortcutSequence<FileFindAction>(new Set(['find-next', 'find-previous']))
  return {
    reset: sequence.reset,
    match(event: Key, surface: Surface) {
      const result = sequence.match(optionLetter(event), !!event.isComposing, profiles[surface])
      if (result || event.isComposing || event.defaultPrevented) return result
      if (
        surface === 'replacement' &&
        event.key === 'Enter' &&
        !event.metaKey &&
        !event.altKey &&
        !event.ctrlKey &&
        !event.shiftKey
      )
        return event.repeat ? 'prefix' : 'replace-one'
      return null
    },
  }
}
