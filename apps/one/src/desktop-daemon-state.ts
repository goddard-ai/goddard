import type { ResponsePayload, WakuClient } from '@waku/client'
import { proxy, ref } from 'onyxia/valtio'

type TaskState = Extract<ResponsePayload, { type: 'taskState' }>
type Phase = 'unconfigured' | 'connecting' | 'connected' | 'disconnected' | 'error'

// Catalog changes drive notifications and follow-up dispatch even when the
// window stops receiving animation frames. Keep the client and each immutable
// daemon response by reference so subscriptions never proxy the wire objects.
export function createDesktopDaemonState(configurationError: string | null) {
  const state = proxy<{
    phase: Phase
    error: string | null
    connectedClient: ReturnType<typeof ref<WakuClient>> | null
    catalogCurrent: boolean
    taskState: ReturnType<typeof ref<TaskState>> | null
  }>({
    phase: configurationError === null ? 'connecting' : 'error',
    error: configurationError,
    connectedClient: null,
    catalogCurrent: false,
    taskState: null,
  })
  return {
    state,
    setStatus(phase: Phase, error: string | null) {
      state.phase = phase
      state.error = error
    },
    setConnectedClient(client: WakuClient | null) {
      // Keep the last catalog visible offline, but never dispatch follow-ups
      // or infer task completions from it on a new connection.
      state.catalogCurrent = false
      state.connectedClient = client && ref(client)
    },
    publishCatalog(client: WakuClient, catalog: TaskState) {
      if (state.connectedClient !== client) return false
      state.taskState = ref(catalog)
      state.catalogCurrent = true
      return true
    },
    setTaskState(update: null | ((current: TaskState | null) => TaskState | null)) {
      const next = typeof update === 'function' ? update(state.taskState) : update
      if (!next) state.catalogCurrent = false
      state.taskState = next && ref(next)
    },
  }
}
