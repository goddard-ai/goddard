import type { PayloadDescriptor, TranscriptWindow, WakuClient } from '@waku/client'
import { proxy, readonly } from 'onyxia/valtio'
import {
  MissingTranscriptEntry,
  readEarlierTranscript,
  readSavedTranscript,
  readTranscriptAround,
  type SavedTranscript,
} from './transcript-data'
import { createRecentTranscripts, type RecentTranscripts } from './recent-transcripts'
import { utf8Length } from './utf8'
import { missingTranscriptEntry, type TranscriptPosition } from './transcript-position'
import { readActivityPatch } from './reasoning-payload'
import type { FindMatch } from './live-transcript-find'

type TranscriptState = {
  taskId: string | null
  targetMessage: string | null
  data: SavedTranscript | null
  error: string | null
  loadingSince: number | null
  loading: boolean
  loadingEarlier: boolean
  loadingPayload: string | null
  open(
    client: WakuClient,
    taskId: string,
    target?: string | FindMatch,
    onMissing?: () => void,
  ): Promise<void>
  openParked(
    client: WakuClient,
    taskId: string,
    position: TranscriptPosition,
    onAround: (id: string) => void,
    onMissing: () => void,
  ): Promise<void>
  earlier(client: WakuClient): Promise<void>
  moreMessage(client: WakuClient, messageId: string): Promise<void>
  moreActivity(
    client: WakuClient,
    activityId: string,
    field: 'arguments' | 'output' | 'detail' | 'reasoning' | 'fileChanges' | 'imageUrls',
  ): Promise<void>
  retry(client: WakuClient): Promise<void>
  retain(recent: RecentTranscripts): void
  clear(): void
}

export function createTranscriptStore() {
  let generation = 0
  let owner: WakuClient | null = null
  let targetMessage: string | FindMatch | undefined
  let missingHandler: (() => void) | undefined
  let cache = createRecentTranscripts()
  let visit: ReturnType<RecentTranscripts['visit']> | undefined
  const state$ = proxy<TranscriptState>({
    taskId: null,
    targetMessage: null,
    data: null,
    error: null,
    loadingSince: null,
    loading: false,
    loadingEarlier: false,
    loadingPayload: null,
    open,
    openParked,
    earlier,
    moreMessage,
    moreActivity,
    retry,
    retain,
    clear,
  })

  function retain(recent: RecentTranscripts) {
    cache = recent
    if (owner && state$.taskId) visit = cache.visit(owner, state$.taskId)
  }

  function leave() {
    visit?.leave(targetMessage ? null : state$.data)
    visit = undefined
  }

  function clear() {
    generation++
    leave()
    targetMessage = undefined
    missingHandler = undefined
    state$.taskId = null
    state$.targetMessage = null
    state$.data = null
    state$.error = null
    state$.loadingSince = null
    state$.loading = false
    state$.loadingEarlier = false
    state$.loadingPayload = null
  }

  async function retry(client: WakuClient) {
    const taskId = state$.taskId
    if (!taskId || state$.loading) return
    await open(client, taskId, targetMessage, missingHandler)
  }

  async function open(
    client: WakuClient,
    taskId: string,
    target?: string | FindMatch,
    onMissing?: () => void,
  ) {
    const request = ++generation
    const current = owner === client && state$.taskId === taskId && !targetMessage ? state$.data : null
    leave()
    owner = client
    visit = cache.visit(client, taskId)
    missingHandler = onMissing
    targetMessage = target
    const messageId = typeof target === 'string' ? target : target?.entryId
    const saved = messageId ? null : (current ?? visit.data)
    state$.taskId = taskId
    state$.targetMessage = messageId ?? null
    state$.data = saved
    state$.error = null
    state$.loadingSince = performance.now()
    state$.loading = true
    state$.loadingEarlier = false
    state$.loadingPayload = null
    try {
      const data = messageId
        ? await readTranscriptAround(client, taskId, messageId)
        : await readSavedTranscript(
            client,
            taskId,
            saved?.kind === 'window' ? saved.window.revision : undefined,
          )
      if (request === generation && data.kind === 'window' && typeof target === 'object')
        await loadMatch(client, data.window, target, () => request === generation)
      if (request === generation) {
        if (data.kind === 'window' && data.window.unchanged && saved?.kind === 'window') {
          // Keep the cached pages and payloads; the latest response carries
          // fresh session metadata even when the transcript revision matches.
          saved.window.sessionHeader = data.window.sessionHeader
          saved.window.queuedMessages = data.window.queuedMessages
          saved.window.eventCursor = data.window.eventCursor
          state$.data = saved
        } else state$.data = data
      }
    } catch (cause) {
      if (request === generation && onMissing && cause instanceof MissingTranscriptEntry) {
        clear()
        onMissing()
        return
      }
      if (request === generation)
        state$.error = cause instanceof Error ? cause.message : 'Could not load this task.'
    } finally {
      if (request === generation) {
        state$.loadingSince = null
        state$.loading = false
      }
    }
  }

  async function openParked(
    client: WakuClient,
    taskId: string,
    position: TranscriptPosition,
    onAround: (id: string) => void,
    onMissing: () => void,
  ) {
    const opening = open(client, taskId)
    const request = generation
    await opening
    if (request !== generation || state$.data?.kind !== 'window') return
    const missing = missingTranscriptEntry(position, state$.data.window)
    if (!missing) return
    onAround(missing)
    let fallback: Promise<void> | undefined
    await open(client, taskId, missing, () => {
      onMissing()
      fallback = open(client, taskId)
    })
    await fallback
  }

  async function moreMessage(client: WakuClient, messageId: string) {
    const data = state$.data
    const taskId = state$.taskId
    if (state$.loading || state$.loadingPayload || data?.kind !== 'window' || !taskId) return
    const entry = data.window.entries.find(
      (item) => item.data.kind === 'message' && item.data.message.id === messageId,
    )
    if (!entry || entry.data.kind !== 'message') return
    const message = entry.data.message
    const field = message.display_content != null ? 'displayContent' : 'content'
    const descriptor = entry.data.payloads.find((item) => item.field === field)
    const initial = message.display_content ?? message.content
    const offset = utf8Length(initial)
    if (!descriptor || offset >= descriptor.bytes) return
    const request = generation
    state$.loadingPayload = messageId
    state$.error = null
    try {
      const payload = await readTextChunk(client, taskId, messageId, descriptor, offset)
      if (request !== generation) return
      const current = state$.data
      if (current?.kind !== 'window') return
      const target = current.window.entries.find(
        (item) => item.data.kind === 'message' && item.data.message.id === messageId,
      )
      if (!target || target.data.kind !== 'message') return
      const currentText =
        field === 'displayContent'
          ? target.data.message.display_content
          : target.data.message.content
      if (currentText !== initial) return
      if (field === 'displayContent')
        target.data.message.display_content = initial + payload.content
      else target.data.message.content = initial + payload.content
    } catch (cause) {
      if (request === generation)
        state$.error = cause instanceof Error ? cause.message : 'Could not load message content.'
    } finally {
      if (request === generation) state$.loadingPayload = null
    }
  }

  async function moreActivity(
    client: WakuClient,
    activityId: string,
    field: 'arguments' | 'output' | 'detail' | 'reasoning' | 'fileChanges' | 'imageUrls',
  ) {
    const data = state$.data
    const taskId = state$.taskId
    if (state$.loading || state$.loadingPayload || data?.kind !== 'window' || !taskId) return
    const entry = data.window.entries.find(
      (item) => item.data.kind === 'activity' && item.data.activity.id === activityId,
    )
    if (!entry || entry.data.kind !== 'activity') return
    const descriptor = entry.data.payloads.find((item) => item.field === field)
    if (field === 'reasoning' || field === 'fileChanges' || field === 'imageUrls') {
      if (!descriptor?.available) return
      const property =
        field === 'fileChanges'
          ? 'file_changes'
          : field === 'imageUrls'
            ? 'image_urls'
            : 'reasoning'
      const initial = JSON.stringify(entry.data.activity[property])
      const request = generation
      state$.loadingPayload = activityId
      state$.error = null
      try {
        const patch = await readActivityPatch(client, taskId, activityId, descriptor, field)
        const current = state$.data
        if (request !== generation || current?.kind !== 'window') return
        const target = current.window.entries.find(
          (item) => item.data.kind === 'activity' && item.data.activity.id === activityId,
        )
        if (
          target?.data.kind === 'activity' &&
          JSON.stringify(target.data.activity[property]) === initial &&
          target.data.payloads.find((item) => item.field === field)?.revision ===
            descriptor.revision
        )
          Object.assign(target.data.activity, patch)
      } catch (cause) {
        if (request === generation)
          state$.error = cause instanceof Error ? cause.message : 'Could not load activity details.'
      } finally {
        if (request === generation) state$.loadingPayload = null
      }
      return
    }
    const initial = entry.data.activity[field] ?? ''
    const offset = utf8Length(initial)
    if (!descriptor?.available || offset >= descriptor.bytes) return
    const request = generation
    state$.loadingPayload = activityId
    state$.error = null
    try {
      const payload = await readTextChunk(client, taskId, activityId, descriptor, offset)
      if (request !== generation) return
      const current = state$.data
      if (current?.kind !== 'window') return
      const target = current.window.entries.find(
        (item) => item.data.kind === 'activity' && item.data.activity.id === activityId,
      )
      if (
        !target ||
        target.data.kind !== 'activity' ||
        (target.data.activity[field] ?? '') !== initial
      )
        return
      target.data.activity[field] = initial + payload.content
      if (payload.complete && descriptor.truncated) target.data.activity.output_truncated = true
    } catch (cause) {
      if (request === generation)
        state$.error = cause instanceof Error ? cause.message : 'Could not load activity content.'
    } finally {
      if (request === generation) state$.loadingPayload = null
    }
  }

  async function earlier(client: WakuClient) {
    const data = state$.data
    if (
      state$.loading ||
      state$.loadingEarlier ||
      data?.kind !== 'window' ||
      !data.window.hasMoreBefore
    )
      return
    const request = generation
    state$.loadingEarlier = true
    state$.error = null
    try {
      const window = await readEarlierTranscript(client, data.window)
      if (request === generation) state$.data = { kind: 'window', window }
    } catch (cause) {
      if (request === generation)
        state$.error = cause instanceof Error ? cause.message : 'Could not load earlier history.'
    } finally {
      if (request === generation) state$.loadingEarlier = false
    }
  }

  return readonly(state$)
}

async function readTextChunk(
  client: WakuClient,
  sessionId: string,
  entryId: string,
  descriptor: PayloadDescriptor,
  offset: number,
) {
  const { field, revision, bytes } = descriptor
  const kind = field === 'content' || field === 'displayContent' ? 'message' : 'activity'
  const response = await client.request({
    type: 'readTranscriptPayload',
    request: { sessionId, entryId, field, expectedRevision: revision, offset, limit: 65536 },
  })
  if (response.type !== 'transcriptPayload')
    throw new Error(`The daemon returned an invalid ${kind} payload.`)
  const payload = response.payload
  if (
    payload.entryId !== entryId ||
    payload.field !== field ||
    payload.stale ||
    payload.revision !== revision
  )
    throw new Error(`The ${kind} changed. Reload the task to continue.`)
  if (payload.unavailable)
    throw new Error(
      `${kind === 'message' ? 'Message' : 'Activity'} content is unavailable: ${payload.unavailable}`,
    )
  const end = offset + utf8Length(payload.content)
  if (
    payload.offset !== offset ||
    payload.totalBytes !== bytes ||
    !payload.content ||
    end > bytes ||
    payload.complete !== (end === bytes)
  )
    throw new Error(`The daemon returned an incomplete ${kind} range.`)
  return { content: payload.content, complete: payload.complete, end }
}

// Around windows carry only a prefix. Extend that prefix through the match before
// publishing the row so subsequent manual paging still starts at the right byte.
async function loadMatch(
  client: WakuClient,
  window: TranscriptWindow,
  match: FindMatch,
  current: () => boolean,
) {
  const { entryId, field, offset, len } = match
  if (offset == null || len == null || (field !== 'content' && field !== 'displayContent' && field !== 'output')) return
  const entry = window.entries.find(({ data }) =>
    data.kind === 'message' ? data.message.id === entryId : data.activity.id === entryId,
  )?.data
  if (!entry) return
  // Raw content offsets cannot address a separate display string.
  if (entry.kind === 'message') {
    if (entry.message.hidden || field !== (entry.message.display_content != null ? 'displayContent' : 'content')) return
  } else if (field !== 'output') return
  const descriptor = entry.payloads.find((item) => item.field === field)
  const end = offset + len
  if (!descriptor?.available || !Number.isSafeInteger(end) || end > descriptor.bytes) return
  const initial = entry.kind === 'message' ? (entry.message.display_content ?? entry.message.content) : (entry.activity.output ?? '')
  let cursor = utf8Length(initial)
  if (cursor >= end) return
  const parts = [initial]
  while (cursor < end && current()) {
    const payload = await readTextChunk(client, window.sessionId, entryId, descriptor, cursor)
    if (!current()) return
    parts.push(payload.content)
    cursor = payload.end
  }
  if (entry.kind === 'message') {
    if (field === 'displayContent') entry.message.display_content = parts.join('')
    else entry.message.content = parts.join('')
  } else {
    entry.activity.output = parts.join('')
    if (cursor === descriptor.bytes && descriptor.truncated) entry.activity.output_truncated = true
  }
}
