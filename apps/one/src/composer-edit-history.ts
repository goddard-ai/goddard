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

// A label can arrive after the original paste was recorded. Follow only
// the same revision, keeping the offsets from the earlier snapshot.
function refreshLabels(previous: ComposerSelection, current: ComposerSelection) {
  if (!previous.pastes?.length || !current.pastes?.length) return previous
  const labels = new Map(current.pastes.map(paste => [paste.revision, paste.category]))
  const pastes = previous.pastes.map(paste => {
    const category = labels.get(paste.revision)
    return category && !paste.category ? { ...paste, category } : paste
  })
  return { ...previous, pastes }
}

function sameContent(a: ComposerSelection, b: ComposerSelection) {
  return a.value === b.value &&
    (a.pastes?.length ?? 0) === (b.pastes?.length ?? 0) &&
    (a.pastes ?? []).every((paste, i) => {
      const other = b.pastes![i]!
      return paste.revision === other.revision && paste.start === other.start && paste.end === other.end
    })
}

// Keep controlled replacements and edits that unmount the native field.
// Otherwise AppKit owns typing, selection and undo.
export function createComposerEditHistory() {
  const undo: ComposerEdit[] = []
  const redo: ComposerEdit[] = []
  let version: Version
  let nativeStart: ComposerSelection | undefined

  function sync(current: Version) {
    if (current === version) return
    nativeStart = undefined
    undo.length = 0
    redo.length = 0
    version = current
  }

  return {
    record(current: Version, next: number, before: ComposerSelection, after: ComposerSelection) {
      sync(current)
      version = next
      redo.length = 0
      // Switching fields or reloading the chip editor discards AppKit undo.
      // Keep the intervening native edits together so undo can reach the
      // previous paste, even if the last chip was cut or replaced.
      const previous = undo.at(-1)
      const start = previous?.after ?? nativeStart
      nativeStart = undefined
      if (start && (before.pastes?.length || after.pastes?.length)) {
        const restored = refreshLabels(start, before)
        if (previous) previous.after = restored
        if (!sameContent(restored, before)) undo.push({ before: restored, after: before })
      }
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
    nativeEdit(current: Version, next: number, edit?: ComposerEdit) {
      if (edit && !edit.after.pastes?.length) return this.record(current, next, edit.before, edit.after)
      sync(current)
      // A reopened draft can already contain a chip before this visit's
      // first controlled edit. Remember only its initial snapshot.
      if (!undo.length && !nativeStart && edit && edit.before.value.length <= 1024 * 1024)
        nativeStart = edit.before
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
