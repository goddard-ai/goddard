import { splicePastes, type InlinePaste } from './composer-inline-pastes'

export type ComposerSelection = {
  value: string
  start: number
  end: number
  direction?: string
  pastes?: readonly InlinePaste[]
}

// A palette action can arrive before the field has rendered the latest
// draft. Never splice or restore text from the previous field value.
export function composerSelection(
  value: string,
  field: Pick<
    HTMLTextAreaElement,
    'value' | 'selectionStart' | 'selectionEnd' | 'selectionDirection'
  >,
): ComposerSelection {
  if (field.value !== value) return { value, start: value.length, end: value.length }
  const start = field.selectionStart ?? value.length
  return {
    value,
    start,
    end: field.selectionEnd ?? start,
    direction: field.selectionDirection ?? undefined,
  }
}

// Match waku-ui's surround_pair on typed keys only. Option can produce
// brackets on non-US keyboards, so use the resulting character.
export const composerPairs = ['()', '[]', '{}', '""', "''", '``']

export function wrapComposerSelection(
  event: Pick<KeyboardEvent, 'key' | 'metaKey' | 'ctrlKey'>,
  value: string,
  field: Parameters<typeof composerSelection>[1],
  pastes?: readonly InlinePaste[],
) {
  if (event.metaKey || event.ctrlKey || event.key.length !== 1) return null
  const pair = composerPairs.find((candidate) => candidate.includes(event.key))
  if (!pair) return null
  const before = composerSelection(value, field)
  const { start, end } = before
  if (start >= end) return null
  const after = {
    ...before,
    value: value.slice(0, start) + pair[0] + value.slice(start, end) + pair[1] + value.slice(end),
    start: start + 1,
    end: end + 1,
  }
  if (pastes?.length) {
    before.pastes = pastes
    const closed = splicePastes(pastes, end, end, end + 1)
    after.pastes = splicePastes(closed, start, start, start + 1)
  }
  return { before, after }
}

export type ComposerEdit = { before: ComposerSelection; after: ComposerSelection }
type Version = number | undefined

// Keep controlled replacements and edits that unmount the native field.
// Otherwise AppKit owns typing, selection and undo.
export function createComposerEditHistory() {
  const undo: ComposerEdit[] = []
  const redo: ComposerEdit[] = []
  let version: Version

  function sync(current: Version) {
    if (current === version) return
    undo.length = 0
    redo.length = 0
    version = current
  }

  return {
    record(current: Version, next: number, before: ComposerSelection, after: ComposerSelection) {
      sync(current)
      version = next
      redo.length = 0
      undo.push({ before, after })
      // Bound both repeated small edits and long pasted drafts.
      let units = 0
      for (let i = undo.length - 1; i >= 0; i--) {
        units += undo[i].before.value.length + undo[i].after.value.length
        if (undo.length - i > 64 || units > 1024 * 1024) {
          undo.splice(0, i + 1)
          break
        }
      }
    },
    nativeEdit(current: Version, next: number, handoff?: ComposerEdit) {
      if (handoff) return this.record(current, next, handoff.before, handoff.after)
      sync(current)
      version = next
      redo.length = 0
    },
    move(
      current: Version,
      value: string,
      forward: boolean,
      write: (selection: ComposerSelection) => number,
    ) {
      sync(current)
      const source = forward ? redo : undo
      const edit = source.at(-1)
      // Let AppKit undo intervening typing until it reaches this boundary.
      if (!edit || value !== (forward ? edit.before : edit.after).value) return false
      version = write(forward ? edit.after : edit.before)
      source.pop()
      const destination = forward ? undo : redo
      destination.push(edit)
      return true
    },
  }
}
