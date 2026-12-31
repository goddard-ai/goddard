import type { ComposerSelection } from './composer-edit-history'
import { pasteLabel, type InlinePaste } from './composer-inline-pastes'

export type ComposerEditorEvent =
  | { kind: 'mounted' | 'loaded' | 'composing'; version: number }
  | {
      kind: 'changed' | 'conflict'
      version: number
      draft: { text: string; start: number; end: number; pastes: InlinePaste[] }
    }

// Native versions belong to one editor mount. They are independent of the
// draft store's versions, which also advance for attachments and annotations.
export function composerEditorLoad(
  version: number,
  selection: ComposerSelection,
  label: string,
  editable: boolean,
) {
  const { value: text, start, end, pastes = [] } = selection
  return {
    kind: 'load',
    version,
    editable,
    label,
    draft: {
      text,
      start,
      end,
      pastes: pastes.map((paste) => ({
        ...paste,
        label: pasteLabel(text.slice(paste.start, paste.end), paste.category),
      })),
    },
  }
}
