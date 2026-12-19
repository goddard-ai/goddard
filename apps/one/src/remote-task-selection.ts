import type { AgentSession, WakuClient } from '@waku/client'
import { proxy, readonly, subscribe } from 'onyxia/valtio'
import type { RemoteTaskTarget } from './desktop-workspace-catalogs'
import { createLiveRuntimeStore } from './live-runtime-store'
import { createTranscriptStore } from './transcript-store'

/** Selection outlives a dropped transport, never a replaced host or removed task. */
export function createRemoteTaskSelection(
  hosts: object,
  connect: (target: RemoteTaskTarget) => Promise<{ client: WakuClient }>,
  resolve: (
    target: RemoteTaskTarget,
  ) => { client: WakuClient | null; task: { status: string } } | null,
) {
  const transcript = createTranscriptStore()
  const state = proxy({
    hostId: null as string | null,
    sessionId: null as string | null,
    connecting: false,
    offline: false,
  })
  let generation = 0
  let disposed = false
  let selected: RemoteTaskTarget | null = null
  let client: WakuClient | null = null

  let status: string | undefined
  const live = createLiveRuntimeStore(() => {
    if (client && selected) void transcript.open(client, selected.sessionId)
  })

  function releaseTask() {
    selected = null
    client = null
    status = undefined
    live.clear()
    transcript.clear()
    state.hostId = null
    state.sessionId = null
    state.offline = false
  }

  function clear() {
    generation++
    state.connecting = false
    releaseTask()
  }

  function sync() {
    if (!selected) return
    const current = resolve(selected)
    if (!current) return releaseTask()
    const changed = current.client !== client
    if (!changed && status === current.task.status) return
    status = current.task.status
    if (changed) {
      live.clear()
      transcript.clear()
      client = current.client
      state.offline = !client
      if (client) void transcript.open(client, selected.sessionId)
    }
    if (client) void live.open(client, current.task as AgentSession)
  }

  const unsubscribe = subscribe(hosts, sync, true)
  return {
    state: readonly(state),
    transcript,
    live,
    clear,
    async select(target: RemoteTaskTarget) {
      if (disposed) return false
      const request = ++generation
      state.connecting = true
      try {
        const opened = await connect(target)
        if (request !== generation || resolve(target)?.client !== opened.client) return false
        if (selected?.identity !== target.identity || selected?.sessionId !== target.sessionId)
          client = null
        selected = target
        state.hostId = target.hostId
        state.sessionId = target.sessionId
        sync()
        return true
      } catch (error) {
        if (request !== generation) return false
        throw error
      } finally {
        if (request === generation) state.connecting = false
      }
    },
    dispose() {
      disposed = true
      unsubscribe()
      clear()
    },
  }
}
