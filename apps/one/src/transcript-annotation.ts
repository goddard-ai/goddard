import type { ComposerDraftAnnotation } from '@waku/client'

type Endpoint = Element & { parentElement: Element | null }
export type TranscriptSelection = {
  anchorNode: Endpoint | null
  focusNode: Endpoint | null
  isCollapsed: boolean
  rangeCount: number
  toString(): string
  removeAllRanges(): void
}

// Native selection exposes the painted text. Keep its exact bytes, including
// line breaks, instead of searching for it in the provider's markdown.
export function selectedPassage(selection: TranscriptSelection | null, owner: HTMLElement) {
  if (!selection || selection.isCollapsed || selection.rangeCount !== 1) return null
  function row(node: Endpoint | null) {
    const element = node?.nodeType === 1 ? (node as Element) : node?.parentElement
    return element?.closest('[data-annotation-message]')
  }
  const anchor = row(selection.anchorNode)
  if (!anchor || anchor !== row(selection.focusNode) || !owner.contains(anchor)) return null
  const messageId = anchor.getAttribute('data-annotation-message')
  const text = selection.toString()
  if (!messageId || !text.trim()) return null
  return { messageId, text }
}

export function pinPassage(
  existing: readonly ComposerDraftAnnotation[],
  passage: { messageId: string; text: string },
  comment: string,
): ComposerDraftAnnotation {
  const id = existing.reduce((next, item) => Math.max(next, item.id + 1), 1)
  if (!Number.isSafeInteger(id)) throw new Error('Could not assign an annotation ID.')
  return {
    id,
    message_id: passage.messageId,
    comment,
    spans: [
      {
        row: 'message-' + passage.messageId,
        index: 0,
        start: 0,
        end: new TextEncoder().encode(passage.text).length,
        text: passage.text,
        block_break: false,
      },
    ],
  }
}
