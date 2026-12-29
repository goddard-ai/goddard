import type {
  AgentSession,
  ComposerDraftAnnotation,
  ComposerDraftFileAnnotation,
} from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'
import { composerDraftTarget } from './composer-drafts'

type Endpoint = Element & { parentElement: Element | null }
export type AnnotationPassage = {
  messageId: string
  text: string
  editing?: { id: number; comment: string; version: number }
  span?: { text: string; start: number; end: number }
  blockIndex?: number
  file?: ComposerDraftFileAnnotation
}

/** Convert a repository-relative file into a path inside the task workspace. */
export function annotationWorkspacePath(
  workspace: string,
  root: string,
  path: string,
): string | null {
  const windows = /^[a-z]:[\\/]/i.test(workspace) || workspace.startsWith('\\\\')
  const clean = (value: string) => {
    const normalized = (windows ? value.replace(/\\/g, '/') : value).replace(/\/+$/, '') || '/'
    return windows && /^[a-z]:$/i.test(normalized) ? normalized + '/' : normalized
  }
  const work = clean(workspace)
  const repo = clean(root)
  if (
    work.includes('\0') ||
    repo.includes('\0') ||
    !path ||
    path.includes('\0') ||
    path.startsWith('/') ||
    (windows && (path.includes('\\') || /^[a-z]:/i.test(path))) ||
    path.split('/').some((part) => !part || part === '.' || part === '..')
  )
    return null
  const validRoot = (value: string) =>
    value.startsWith('/') || (windows && /^[a-z]:\//i.test(value))
  if (
    !validRoot(work) ||
    !validRoot(repo) ||
    work.split('/').some((part) => part === '.' || part === '..') ||
    repo.split('/').some((part) => part === '.' || part === '..')
  )
    return null
  const compare = (value: string) => (windows ? value.toLowerCase() : value)
  if (compare(work) === compare(repo)) return path
  const prefix = repo.endsWith('/') ? repo : repo + '/'
  if (!compare(work).startsWith(compare(prefix))) return null
  const subdir = work.slice(prefix.length)
  const filePrefix = subdir + '/'
  return compare(path).startsWith(compare(filePrefix))
    ? path.slice(filePrefix.length) || null
    : null
}

// A modal may own the active transcript. Ignore only that enclosing dialog.
export function annotationShortcutBlocked(
  owner: Element | null,
  document: Pick<Document, 'querySelector' | 'querySelectorAll'>,
) {
  if (!owner || document.querySelector('[role="menu"], [role="listbox"]')) return true
  return Array.from(document.querySelectorAll('dialog[open], [role="dialog"]')).some(
    (dialog) => !dialog.contains(owner),
  )
}

export type TranscriptSelection = {
  anchorNode: Endpoint | null
  anchorOffset?: number
  focusOffset?: number
  focusNode: Endpoint | null
  isCollapsed: boolean
  rangeCount: number
  toString(): string
  removeAllRanges(): void
}

export function selectedTranscriptQuery(
  selection: TranscriptSelection | null,
  owner: Element | null,
) {
  if (!owner || !selection || selection.isCollapsed || selection.rangeCount !== 1) return null
  const { anchorNode, focusNode } = selection
  if (!anchorNode || !focusNode || !owner.contains(anchorNode) || !owner.contains(focusNode))
    return null
  const text = selection.toString()
  return text && !/[\r\n]/.test(text) ? text : null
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
  const { anchorNode, focusNode, anchorOffset, focusOffset } = selection
  if (
    anchorNode?.nodeType === 3 &&
    anchorNode === focusNode &&
    anchorOffset != null &&
    focusOffset != null
  ) {
    const value = anchorNode.textContent ?? ''
    const start = Math.min(anchorOffset, focusOffset)
    const end = Math.max(anchorOffset, focusOffset)
    if (start >= 0 && end <= value.length && value.slice(start, end) === text) {
      const encoder = new TextEncoder()
      const offset = encoder.encode(value.slice(0, start)).length
      return {
        messageId,
        text,
        span: { text: value, start: offset, end: offset + encoder.encode(text).length },
      }
    }
  }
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
        row: passage.file?.plan_session
          ? 'plan-preview-' + passage.file.plan_session
          : passage.file
            ? (passage.blockIndex != null ? 'file-preview-' : 'file:') + passage.file.path
            : 'message-' + passage.messageId,
        index: (passage.blockIndex ?? 0) * 65536,
        start: 0,
        end: new TextEncoder().encode(passage.text).length,
        text: passage.text,
        ...passage.span,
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
  task: Pick<AgentSession, 'id' | 'incognito'> & { draftProjectId?: string },
  passage: AnnotationPassage,
  comment: string,
) {
  if (passage.file?.plan_session && (passage.file.plan_session !== task.id || task.draftProjectId))
    throw new Error('The planning task changed. Select the passage again.')
  const target = composerDraftTarget(task, task.draftProjectId)
  const existing = (store.drafts[target.id]?.draft.annotations ?? []).map((item) => ({
    ...item,
    spans: [...item.spans],
  }))
  store.setAnnotations(target, [...existing, pinPassage(existing, passage, comment)])
  return store.save(target)
}
