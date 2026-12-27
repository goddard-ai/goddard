type EditorKey = Pick<KeyboardEvent, 'key' | 'shiftKey' | 'ctrlKey' | 'altKey' | 'metaKey'>

// Both Enter and the macOS steer shortcut resubmit the edited turn.
// Let the native field handle line breaks and composition.
export function rewindEditorKey(event: EditorKey, composing: boolean) {
  if (composing || event.shiftKey || event.altKey || event.ctrlKey) return
  if (event.key === 'Escape' && !event.metaKey) return 'cancel'
  if (event.key === 'Enter') return 'submit'
}
