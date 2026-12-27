import { annotationQuote } from './annotation-submission'
import type { createComposerDraftStore } from './composer-draft-store'
import type { AnnotationPassage, TranscriptSelection } from './transcript-annotation'

export type TranscriptPins = { store: ReturnType<typeof createComposerDraftStore>; session: string }

export function pressedTranscriptPassage(
  pins: TranscriptPins,
  selection: TranscriptSelection | null,
  target: Element,
  option = false,
): AnnotationPassage | null {
  const slot = pins.store.drafts[pins.session]
  if (
    (!option && !slot?.draft.annotations?.length) ||
    !selection?.isCollapsed ||
    selection.rangeCount !== 1
  )
    return null
  const { anchorNode: node, anchorOffset: at } = selection
  if (!node || node !== selection.focusNode || node.nodeType !== 3 || !target.contains?.(node))
    return null
  const row = node.parentElement?.closest('[data-annotation-message]')
  const messageId = row?.getAttribute('data-annotation-message')
  const text = node.textContent
  if (
    !row ||
    !messageId ||
    !text ||
    at == null ||
    !Number.isSafeInteger(at) ||
    at < 0 ||
    at > text.length
  )
    return null
  // A collapsed caret names a text node, not the GPUI element ordinal.
  // Require a unique location in the row before reopening a saved span.
  const painted = row.textContent ?? ''
  const offset = painted.indexOf(text)
  if (offset < 0 || painted.lastIndexOf(text) !== offset) return null
  for (const item of [...(slot?.draft.annotations ?? [])].reverse()) {
    if (!slot || item.message_id !== messageId || item.file || item.history) continue
    let quote: string
    try {
      quote = annotationQuote({ ...item, spans: [...item.spans] })
    } catch {
      continue
    }
    if (!quote) continue
    const span = item.spans[0]
    const start = painted.indexOf(quote)
    if (span && item.spans.length === 1 && span.text === text) {
      const bytes = new TextEncoder().encode(text.slice(0, at)).length
      if (bytes < span.start || bytes > span.end) continue
    } else {
      if (
        start < 0 ||
        start !== painted.lastIndexOf(quote) ||
        offset + at < start ||
        offset + at > start + quote.length
      )
        continue
    }
    return {
      messageId,
      text: quote,
      editing: { id: item.id, comment: item.comment ?? '', version: slot.version },
    }
  }
  if (!option) return null
  const start = text.slice(0, at).lastIndexOf('\n') + 1
  const end = text.indexOf('\n', at)
  const line = text.slice(start, end < 0 ? undefined : end)
  if (!line.trim()) return null
  const encoder = new TextEncoder()
  const byte = encoder.encode(text.slice(0, start)).length
  return {
    messageId,
    text: line,
    span: { text, start: byte, end: byte + encoder.encode(line).length },
  }
}
