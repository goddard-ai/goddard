export type ComposerSelection = {
  value: string
  start: number
  end: number
  direction?: string
}

type Edit = { before: ComposerSelection; after: ComposerSelection }
type Version = number | undefined

// One's macOS controlled value setter replaces textStorage directly. Remember
// those replacements only. Native typing and its undo stay in the field.
export function createComposerEditHistory() {
  const undo: Edit[] = []
  const redo: Edit[] = []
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
    nativeEdit(current: Version, next: number) {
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
