import type {
  AgentSession,
  ComposerDraftAnnotation,
  ComposerDraftFileAnnotation,
} from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'

type Endpoint = Element & { parentElement: Element | null }
export type AnnotationPassage = {
  messageId: string
  text: string
  file?: ComposerDraftFileAnnotation
}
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
  passage: AnnotationPassage,
  comment: string,
): ComposerDraftAnnotation {
  const id = existing.reduce((next, item) => Math.max(next, item.id + 1), 1)
  if (!Number.isSafeInteger(id)) throw new Error('Could not assign an annotation ID.')
  return {
    id,
    message_id: passage.messageId,
    comment,
    ...(passage.file ? { file: passage.file } : {}),
    spans: [
      {
        row: passage.file ? 'file:' + passage.file.path : 'message-' + passage.messageId,
        index: 0,
        start: 0,
        end: new TextEncoder().encode(passage.text).length,
        text: passage.text,
        block_break: false,
      },
    ],
  }
}

/** Convert a native text field's UTF-16 selection to the desktop's UTF-8 file range. */
export function selectedFilePassage(
  path: string,
  text: string,
  start: number,
  end: number,
): AnnotationPassage | null {
  const splitsSurrogate = (at: number) =>
    at > 0 &&
    at < text.length &&
    text.charCodeAt(at - 1) >= 0xd800 &&
    text.charCodeAt(at - 1) <= 0xdbff &&
    text.charCodeAt(at) >= 0xdc00 &&
    text.charCodeAt(at) <= 0xdfff
  if (
    !path ||
    !Number.isSafeInteger(start) ||
    !Number.isSafeInteger(end) ||
    start < 0 ||
    end <= start ||
    end > text.length ||
    splitsSurrogate(start) ||
    splitsSurrogate(end)
  )
    return null
  const selected = text.slice(start, end)
  const encoder = new TextEncoder()
  const byteStart = encoder.encode(text.slice(0, start)).length
  const startLine = 1 + (text.slice(0, start).match(/\n/g)?.length ?? 0)
  return {
    messageId: '00000000-0000-0000-0000-000000000000',
    text: selected,
    file: {
      path,
      start: byteStart,
      end: byteStart + encoder.encode(selected).length,
      start_line: startLine,
      end_line: startLine + (selected.match(/\n/g)?.length ?? 0),
    },
  }
}

/** Add the selected quote to the owning task's existing draft. */
export function appendPassageToDraft(
  store: ReturnType<typeof createComposerDraftStore>,
  task: Pick<AgentSession, 'id' | 'incognito'>,
  passage: AnnotationPassage,
  comment: string,
) {
  const existing = (store.drafts[task.id]?.draft.annotations ?? []).map((item) => ({
    ...item,
    spans: [...item.spans],
  }))
  store.setAnnotations(task, [...existing, pinPassage(existing, passage, comment)])
  return store.save(task)
}
