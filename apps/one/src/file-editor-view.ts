type EditorField = Pick<
  HTMLTextAreaElement,
  | 'selectionStart'
  | 'selectionEnd'
  | 'selectionDirection'
  | 'scrollTop'
  | 'scrollLeft'
  | 'value'
  | 'setSelectionRange'
>

export function captureEditorView(field: EditorField) {
  return {
    start: field.selectionStart ?? 0,
    end: field.selectionEnd ?? field.selectionStart ?? 0,
    direction: field.selectionDirection ?? 'none',
    top: field.scrollTop,
    left: field.scrollLeft,
  }
}

export type EditorView = ReturnType<typeof captureEditorView>

export function restoreEditorView(field: EditorField, saved: EditorView) {
  // A disk reload can shorten the file or put a surrogate pair across an old boundary.
  const text = field.value
  const clamp = (offset: number) => {
    const index = Math.min(text.length, Math.max(0, offset))
    const code = text.charCodeAt(index)
    return index > 0 && code >= 0xdc00 && code <= 0xdfff && text.codePointAt(index - 1)! > 0xffff
      ? index - 1
      : index
  }
  field.setSelectionRange(clamp(saved.start), clamp(saved.end), saved.direction)
  field.scrollTop = saved.top
  field.scrollLeft = saved.left
}

// A newly attached field may clamp offsets until its first layout. Retry once
// only if the user hasn't already moved the selection or scrolled.
export function pendingEditorScroll(field: EditorField, saved: EditorView) {
  const { start, end, top, left } = captureEditorView(field)
  if (top === saved.top && left === saved.left) return
  return () => {
    if (field.selectionStart !== start || field.selectionEnd !== end) return
    if (field.scrollTop !== top || field.scrollLeft !== left) return
    field.scrollTop = saved.top
    field.scrollLeft = saved.left
  }
}

// Keep only numeric coordinates and the consumed jump id, never editor contents
// or native nodes. Keys include the daemon, task, privacy mode and checkout.
export function createEditorViews(limit = 128) {
  const views = new Map<string, { view: EditorView; positionId: string | null }>()
  return {
    save(key: string, view: EditorView, positionId: string | null) {
      views.delete(key)
      views.set(key, { view, positionId })
      if (views.size > limit) views.delete(views.keys().next().value!)
    },
    get(key: string) {
      return views.get(key)
    },
  }
}

export const editorViews = createEditorViews()

export function editorLineAt(text: string, offset: number) {
  let line = 1
  for (let i = 0; i < Math.min(offset, text.length); i++) {
    if (text.charCodeAt(i) === 10) line++
  }
  return line
}

export function editorRevealTop(
  current: number,
  viewport: number,
  content: number,
  top: number,
  lineHeight: number,
) {
  if (viewport <= 0 || content <= 0) return current
  if (top >= current + lineHeight && top + 2 * lineHeight <= current + viewport) return current
  return Math.max(0, Math.min(content - viewport, top - viewport * 0.35))
}

export function revealEditorRange(field: HTMLTextAreaElement, start: number, end: number) {
  const style = getComputedStyle(field)
  const height = Number.parseFloat(style.lineHeight) || 16
  const top =
    (editorLineAt(field.value, start) - 1) * height + (Number.parseFloat(style.paddingTop) || 0)
  const scroll = editorRevealTop(
    field.scrollTop,
    field.clientHeight,
    field.scrollHeight,
    top,
    height,
  )
  field.setSelectionRange(start, end)
  if (field.scrollTop !== scroll) field.scrollTop = scroll
}
