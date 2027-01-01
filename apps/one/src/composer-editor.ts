import { composerListEdit, listProjection } from './composer-list'
import { composerPairs, type ComposerSelection } from './composer-edit-history'
import { pasteLabel, type InlinePaste } from './composer-inline-pastes'

export type ComposerEditorEvent =
  | { kind: 'preview'; revision: string; version: number; x: number; y: number }
  | { kind: 'hidePreview'; version: number }
  | { kind: 'mounted' | 'composing' | 'focus' | 'blur'; version: number }
  | {
      kind: 'editPaste'
      revision: string
      version: number
      start: number
      end: number
      left: number
      top: number
      bottom: number
    }
  | { kind: 'openPaste'; revision: string; version: number; start: number; end: number }
  | { kind: 'picker'; key: string; repeat: boolean; version: number; start: number; end: number }
  | {
      kind: 'copy' | 'cut' | 'paste' | 'undo' | 'redo' | 'selection'
      version: number
      start: number
      end: number
    }
  | {
      kind: 'return'
      version: number
      start: number
      end: number
      metaKey: boolean
      repeat: boolean
    }
  | {
      kind: 'loaded' | 'changed' | 'conflict'
      version: number
      draft: { text: string; start: number; end: number; pastes: InlinePaste[] }
    }

export function composerPastePayload(text: string, pastes: readonly InlinePaste[]) {
  return {
    text,
    pastes: pastes.map((paste) => ({
      ...paste,
      label: pasteLabel(text.slice(paste.start, paste.end), paste.category),
    })),
  }
}

// Native versions belong to one editor mount. They are independent of the
// draft store's versions, which also advance for attachments and annotations.
export function composerEditorLoad(
  version: number,
  selection: ComposerSelection,
  label: string,
  editable: boolean,
  canEditPaste = true,
) {
  const { value: text, start, end, pastes = [] } = selection
  return {
    kind: 'load',
    version,
    editable,
    canEditPaste,
    pairs: composerPairs,
    label,
    bindings: composerEditorBindings(text, start, end, pastes),
    draft: { ...composerPastePayload(text, pastes), start, end },
  }
}

// AppKit decides whether to consume a key synchronously. Supply just the
// changed span for each applicable action, scoped to a version and caret.
export function composerEditorBindings(
  text: string,
  start: number,
  end: number,
  pastes: readonly InlinePaste[],
) {
  if (start !== end) return null
  const projected = listProjection(text, start, pastes)
  if (!projected) return null
  const { value, cursor } = projected
  const edits = []
  for (const action of ['newline', 'indent', 'outdent', 'backspace'] as const) {
    const edit = composerListEdit(value, cursor, action)
    if (!edit) continue
    let from = 0
    let until = value.length
    let nextEnd = edit.value.length
    while (from < cursor && from < edit.cursor && value[from] === edit.value[from]) from++
    while (until > from && nextEnd > from && value[until - 1] === edit.value[nextEnd - 1]) {
      until--
      nextEnd--
    }
    edits.push([
      action,
      { from, until, text: edit.value.slice(from, nextEnd), cursor: edit.cursor },
    ])
  }
  return edits.length ? { cursor, edits: Object.fromEntries(edits) } : null
}
