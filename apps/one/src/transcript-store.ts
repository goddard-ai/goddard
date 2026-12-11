import type { WakuClient } from '@waku/client'
import { proxy, readonly } from 'onyxia/valtio'
import { readEarlierTranscript, readSavedTranscript, type SavedTranscript } from './transcript-data'

type TranscriptState = {
  taskId: string | null
  data: SavedTranscript | null
  error: string | null
  loading: boolean
  loadingEarlier: boolean
  open(client: WakuClient, taskId: string): Promise<void>
  earlier(client: WakuClient): Promise<void>
  clear(): void
}

export function createTranscriptStore() {
  let generation = 0
  const state$ = proxy<TranscriptState>({
    taskId: null, data: null, error: null, loading: false, loadingEarlier: false,
    open, earlier, clear,
  })

  function clear() {
    generation++
    state$.taskId = null
    state$.data = null
    state$.error = null
    state$.loading = false
    state$.loadingEarlier = false
  }

  async function open(client: WakuClient, taskId: string) {
    const request = ++generation
    state$.taskId = taskId
    state$.data = null
    state$.error = null
    state$.loading = true
    state$.loadingEarlier = false
    try {
      const data = await readSavedTranscript(client, taskId)
      if (request === generation) state$.data = data
    } catch (cause) {
      if (request === generation) state$.error = cause instanceof Error ? cause.message : 'Could not load this task.'
    } finally {
      if (request === generation) state$.loading = false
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
