import type { AgentSession, ComposerDraftAnnotation } from '@waku/client'
import { composerDraftTarget } from './composer-drafts'
import { annotationQuote } from './annotation-submission'
import { markdownPassage } from './plan-annotation'
import {
  appendPassageToDraft,
  type AnnotationPassage,
  type TranscriptSelection,
} from './transcript-annotation'
import type { createComposerDraftStore } from './composer-draft-store'

type Store = ReturnType<typeof createComposerDraftStore>
type Task = Pick<AgentSession, 'id' | 'incognito'>

function snapshot(store: Store, session: string) {
  const slot = store.drafts[session]
  return {
    version: slot?.version,
    items: (slot?.draft.annotations ?? []).map((item) => ({ ...item, spans: [...item.spans] })),
  }
}

function editTarget(item: ComposerDraftAnnotation, version: number) {
  return { id: item.id, comment: item.comment ?? '', version }
}

export function existingPlanPassage(store: Store, passage: AnnotationPassage): AnnotationPassage {
  const file = passage.file
  if (!file?.plan_session) return passage
  return existingPassage(store, file.plan_session, passage)
}

export type FileAnnotations = {
  store: Store
  task: Task & { draftProjectId?: string }
  current: () => boolean
}

export function existingFilePassage(owner: FileAnnotations, passage: AnnotationPassage) {
  if (!passage.file || passage.file.plan_session || !owner.current()) return passage
  const target = composerDraftTarget(owner.task, owner.task.draftProjectId)
  return existingPassage(owner.store, target.id, passage)
}

function existingPassage(store: Store, id: string, passage: AnnotationPassage): AnnotationPassage {
  const { items, version } = snapshot(store, id)
  if (version == null) return passage
  const existing = items.findLast((item) => matchesPassage(item, passage))
  return existing ? { ...passage, editing: editTarget(existing, version) } : passage
}

function matchesPassage(item: ComposerDraftAnnotation, passage: AnnotationPassage) {
  const file = passage.file
  if (!file) {
    if (item.file || item.history || item.message_id !== passage.messageId) return false
    try {
      return annotationQuote(item) === passage.text
    } catch {
      return false
    }
  }
  const pin = item.file
  if (
    !pin ||
    (pin.plan_session ?? null) !== (file.plan_session ?? null) ||
    pin.path !== file.path ||
    pin.start !== file.start ||
    pin.end !== file.end ||
    pin.start_line !== file.start_line ||
    pin.end_line !== file.end_line
  )
    return false
  try {
    return annotationQuote(item) === passage.text
  } catch {
    return false
  }
}

// A collapsed native selection reports a UTF-16 caret within the pressed
// text node. Only use it when the pointer and both endpoints agree.
export function pressedPlanPassage(
  store: Store,
  session: string,
  path: string,
  source: string,
  selection: TranscriptSelection | null,
  target: Element,
  option: boolean,
): AnnotationPassage | null {
  return pressedMarkdownPassage(store, session, path, source, selection, target, option, session)
}

export function pressedFilePassage(
  owner: FileAnnotations,
  path: string,
  source: string,
  selection: TranscriptSelection | null,
  target: Element,
  option: boolean,
) {
  if (!owner.current()) return null
  const draft = composerDraftTarget(owner.task, owner.task.draftProjectId)
  return pressedMarkdownPassage(owner.store, draft.id, path, source, selection, target, option)
}

function pressedMarkdownPassage(
  store: Store,
  session: string,
  path: string,
  source: string,
  selection: TranscriptSelection | null,
  target: Element,
  option: boolean,
  plan?: string,
): AnnotationPassage | null {
  if (
    !selection?.isCollapsed ||
    selection.rangeCount !== 1 ||
    !selection.anchorNode ||
    selection.focusNode !== selection.anchorNode ||
    !target.contains?.(selection.anchorNode)
  )
    return null
  const node = selection.anchorNode
  const at = selection.anchorOffset
  const value = node.nodeType === 3 ? node.textContent : null
  if (!value || at == null || !Number.isSafeInteger(at) || at < 0 || at > value.length) return null
  if (!option && !store.drafts[session]?.draft.annotations?.length) return null
  const { items } = snapshot(store, session)
  for (let i = items.length - 1; i >= 0; i--) {
    const pin = items[i]!
    if (pin.file?.path !== path || (pin.file.plan_session ?? undefined) !== plan) continue
    let quote: string
    try {
      quote = annotationQuote(pin)
    } catch {
      continue
    }
    const offset = value.indexOf(quote)
    if (
      offset < 0 ||
      at < offset ||
      at > offset + quote.length ||
      offset !== value.lastIndexOf(quote)
    )
      continue
    const passage = markdownPassage(path, source, quote, value, plan)
    if (!passage) continue
    const hit = existingPassage(store, session, passage)
    if (hit.editing?.id === pin.id) return hit
  }
  if (!option) return null
  const start = at === 0 ? 0 : value.lastIndexOf('\n', at - 1) + 1
  const end = value.indexOf('\n', at)
  const line = markdownPassage(
    path,
    source,
    value.slice(start, end < 0 ? undefined : end),
    value,
    plan,
  )
  return line && existingPassage(store, session, line)
}

export function savePlanPassage(
  store: Store,
  task: Task,
  passage: AnnotationPassage,
  comment: string | null,
) {
  if (passage.file?.plan_session !== task.id)
    throw new Error('The planning task changed. Select the passage again.')
  return savePassage(store, task, passage, comment)
}

export function saveFilePassage(
  owner: FileAnnotations,
  passage: AnnotationPassage,
  comment: string | null,
) {
  if (!owner.current() || !passage.file || passage.file.plan_session)
    throw new Error('The task changed. Select the passage again.')
  return savePassage(owner.store, owner.task, passage, comment)
}

export function saveTranscriptPassage(
  store: Store,
  task: Task,
  passage: AnnotationPassage,
  comment: string | null,
) {
  if (passage.file) throw new Error('Select a transcript passage.')
  return savePassage(store, task, passage, comment)
}

function savePassage(
  store: Store,
  owner: FileAnnotations['task'],
  passage: AnnotationPassage,
  comment: string | null,
) {
  const task = composerDraftTarget(owner, owner.draftProjectId)
  if (store.sending[task.id] || store.uncertain[task.id])
    throw new Error('Wait for the current prompt to finish sending.')
  const edit = passage.editing
  if (!edit) {
    if (comment === null) return Promise.resolve()
    if (passage.file && existingPassage(store, task.id, passage).editing)
      throw new Error('The draft changed. Select the passage again.')
    return appendPassageToDraft(store, owner, passage, comment)
  }
  const { items, version } = snapshot(store, task.id)
  const index = items.findIndex((item) => item.id === edit.id)
  const item = items[index]
  if (
    version !== edit.version ||
    !item ||
    !matchesPassage(item, passage) ||
    (item.comment ?? '') !== edit.comment
  )
    throw new Error('The draft changed. Select the passage again.')
  if (comment === edit.comment) return Promise.resolve()
  if (comment === null) items.splice(index, 1)
  else items[index] = { ...item, comment }
  store.setAnnotations(task, items)
  return store.save(task)
}
