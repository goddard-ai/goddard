import type { WakuClient } from '@waku/client'
import { proxy, readonly } from 'onyxia/valtio'
import { readEarlierTranscript, readSavedTranscript, type SavedTranscript } from './transcript-data'

type TranscriptState = {
  taskId: string | null
  data: SavedTranscript | null
  error: string | null
  loading: boolean
  loadingEarlier: boolean
  loadingPayload: string | null
  open(client: WakuClient, taskId: string): Promise<void>
  earlier(client: WakuClient): Promise<void>
  moreMessage(client: WakuClient, messageId: string): Promise<void>
  clear(): void
}

export function createTranscriptStore() {
  let generation = 0
  const state$ = proxy<TranscriptState>({
    taskId: null, data: null, error: null, loading: false, loadingEarlier: false, loadingPayload: null,
    open, earlier, moreMessage, clear,
  })

  function clear() {
    generation++
    state$.taskId = null
    state$.data = null
    state$.error = null
    state$.loading = false
    state$.loadingEarlier = false
    state$.loadingPayload = null
  }

  async function open(client: WakuClient, taskId: string) {
    const request = ++generation
    state$.taskId = taskId
    state$.data = null
    state$.error = null
    state$.loading = true
    state$.loadingEarlier = false
    state$.loadingPayload = null
    try {
      const data = await readSavedTranscript(client, taskId)
      if (request === generation) state$.data = data
    } catch (cause) {
      if (request === generation) state$.error = cause instanceof Error ? cause.message : 'Could not load this task.'
    } finally {
      if (request === generation) state$.loading = false
    }
  }

  async function moreMessage(client: WakuClient, messageId: string) {
    const data = state$.data
    const taskId = state$.taskId
    if (state$.loadingPayload || data?.kind !== 'window' || !taskId) return
    const entry = data.window.entries.find((item) => item.data.kind === 'message' && item.data.message.id === messageId)
    if (!entry || entry.data.kind !== 'message') return
    const message = entry.data.message
    const field = message.display_content != null ? 'displayContent' : 'content'
    const descriptor = entry.data.payloads.find((item) => item.field === field)
    const initial = message.display_content ?? message.content
    const offset = new TextEncoder().encode(initial).length
    if (!descriptor || offset >= descriptor.bytes) return
    const request = generation
    state$.loadingPayload = messageId
    state$.error = null
    try {
      const response = await client.request({ type: 'readTranscriptPayload', request: {
        sessionId: taskId, entryId: messageId, field, expectedRevision: descriptor.revision, offset, limit: 65536,
      } })
      if (request !== generation) return
      if (response.type !== 'transcriptPayload') throw new Error('The daemon returned an invalid message payload.')
      const payload = response.payload
      if (payload.entryId !== messageId || payload.field !== field || payload.stale || payload.revision !== descriptor.revision) throw new Error('The message changed. Reload the task to continue.')
      if (payload.unavailable) throw new Error(`Message content is unavailable: ${payload.unavailable}`)
      const end = payload.offset + new TextEncoder().encode(payload.content).length
      if (payload.offset !== offset || payload.totalBytes !== descriptor.bytes || !payload.content || end > payload.totalBytes || payload.complete !== (end === payload.totalBytes)) throw new Error('The daemon returned an incomplete message range.')
      const current = state$.data
      if (current?.kind !== 'window') return
      const target = current.window.entries.find((item) => item.data.kind === 'message' && item.data.message.id === messageId)
      if (!target || target.data.kind !== 'message') return
      const currentText = field === 'displayContent' ? target.data.message.display_content : target.data.message.content
      if (currentText !== initial) return
      if (field === 'displayContent') target.data.message.display_content = initial + payload.content
      else target.data.message.content = initial + payload.content
    } catch (cause) {
      if (request === generation) state$.error = cause instanceof Error ? cause.message : 'Could not load message content.'
    } finally {
      if (request === generation) state$.loadingPayload = null
    }
  }

  async function earlier(client: WakuClient) {
    const data = state$.data
    if (state$.loadingEarlier || data?.kind !== 'window' || !data.window.hasMoreBefore) return
    const request = generation
    state$.loadingEarlier = true
    state$.error = null
    try {
      const window = await readEarlierTranscript(client, data.window)
      if (request === generation) state$.data = { kind: 'window', window }
    } catch (cause) {
      if (request === generation) state$.error = cause instanceof Error ? cause.message : 'Could not load earlier history.'
    } finally {
      if (request === generation) state$.loadingEarlier = false
    }
  }

  return readonly(state$)
}
