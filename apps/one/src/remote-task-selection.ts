import type { AgentSession, WakuClient } from '@waku/client'
import { proxy, readonly, subscribe } from 'onyxia/valtio'
import type { TranscriptPosition } from './transcript-position'
import type { InputDraft } from './attention-card'
import type { RemoteTaskTarget } from './desktop-workspace-catalogs'
import { createLiveRuntimeStore } from './live-runtime-store'
import { createTranscriptStore } from './transcript-store'

export type DraftWorktree = Extract<NonNullable<AgentSession['workspace']>, { kind: 'worktree' }>

/** Selection outlives a dropped transport, never a replaced host or removed task. */
export function createRemoteTaskSelection(
  hosts: object,
  connect: (target: RemoteTaskTarget) => Promise<{ client: WakuClient }>,
  resolve: (
    target: RemoteTaskTarget,
  ) => { client: WakuClient | null; task: { status: string } } | null,
) {
  const positions = new WeakMap<object, Map<string, TranscriptPosition>>()
  const inputDrafts = new WeakMap<object, Map<string, InputDraft>>()
  const transcript = createTranscriptStore()
  const state = proxy({
    hostId: null as string | null,
    sessionId: null as string | null,
    draftProjectId: null as string | null,
    draftWorktree: null as DraftWorktree | null,
    draftIncognitoId: null as string | null,
    landing: null as { visit: number; messageId: string } | null,
    connecting: false,
    offline: false,
  })
  let draftCurrent: (() => boolean) | null = null
  let generation = 0
  let disposed = false
  let selected: RemoteTaskTarget | null = null
  let client: WakuClient | null = null

  let status: string | undefined
  const live = createLiveRuntimeStore(() => {
    if (client && selected) void transcript.open(client, selected.sessionId)
  })

  function releaseTask() {
    draftCurrent = null
    state.draftProjectId = null
    state.draftWorktree = null
    state.draftIncognitoId = null
    selected = null
    client = null
    status = undefined
    live.clear()
    transcript.clear()
    state.landing = null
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
    if (draftCurrent && !draftCurrent()) return clear()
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
    beginDraft(hostId: string, projectId: string, current: () => boolean, worktree?: DraftWorktree, incognito = false, privateId?: string) {
      if (disposed || !current()) return false
      // Reopening the mounted project draft keeps its file finder and composer visit valid.
      if (!incognito && !worktree && !state.connecting && !state.draftIncognitoId &&
          !state.draftWorktree && state.hostId === hostId && state.draftProjectId === projectId &&
          draftCurrent?.()) return true
      clear()
      draftCurrent = current
      state.hostId = hostId
      state.draftProjectId = projectId
      state.draftWorktree = worktree ?? null
      state.draftIncognitoId = incognito ? privateId ?? crypto.randomUUID() : null
      return true
    },
    selectedProject() {
      if (selected) return selected
      if (!draftCurrent?.() || !state.hostId || !state.draftProjectId) return null
      return { hostId: state.hostId, projectId: state.draftProjectId }
    },
    captureDraft() {
      const visit = generation
      return () => !disposed && visit === generation && !!draftCurrent?.()
    },
    position(identity: object, sessionId: string) {
      return positions.get(identity)?.get(sessionId)
    },
    savePosition(identity: object, sessionId: string, position: TranscriptPosition) {
      const saved = positions.get(identity) ?? new Map<string, TranscriptPosition>()
      saved.delete(sessionId)
      saved.set(sessionId, position)
      if (saved.size > 8) saved.delete(saved.keys().next().value!)
      positions.set(identity, saved)
    },
    captureVisit(hostId: string, sessionId: string, transport: WakuClient) {
      const visit = generation
      return () =>
        visit === generation &&
        !state.connecting &&
        client === transport &&
        selected?.hostId === hostId &&
        selected.sessionId === sessionId
    },
    attention(hostId: string, sessionId: string, runtimeId: string) {
      const owner = selected
      const transport = client
      if (
        !owner ||
        !transport ||
        owner.hostId !== hostId ||
        owner.sessionId !== sessionId ||
        live.runtimeId !== runtimeId
      )
        return null
      let drafts = inputDrafts.get(owner.identity)
      if (!drafts) {
        drafts = new Map()
        inputDrafts.set(owner.identity, drafts)
      }
      function guard() {
        if (selected !== owner || client !== transport || live.runtimeId !== runtimeId)
          throw new Error('This remote request is no longer active.')
      }
      return {
        drafts,
        async respondPermission(...args: Parameters<typeof live.respondPermission>) {
          guard()
          await live.respondPermission(...args)
        },
        async respondUserInput(...args: Parameters<typeof live.respondUserInput>) {
          guard()
          await live.respondUserInput(...args)
        },
        async clarifyUserInput(...args: Parameters<typeof live.clarifyUserInput>) {
          guard()
          await live.clarifyUserInput(...args)
        },
        async dismissUserInput(...args: Parameters<typeof live.dismissUserInput>) {
          guard()
          await live.dismissUserInput(...args)
        },
      }
    },
    consumeLanding(visit: number) {
      if (state.landing?.visit === visit) state.landing = null
    },
    async select(target: RemoteTaskTarget, messageId?: string, current = () => true) {
      if (disposed || !current()) return false
      const request = ++generation
      state.connecting = true
      try {
        const opened = await connect(target)
        if (request !== generation || !current() || resolve(target)?.client !== opened.client)
          return false
        if (selected?.identity !== target.identity || selected?.sessionId !== target.sessionId)
          client = null
        state.landing = messageId ? { visit: request, messageId } : null
        draftCurrent = null
        state.draftProjectId = null
        state.draftWorktree = null
        state.draftIncognitoId = null
        selected = target
        state.hostId = target.hostId
        state.sessionId = target.sessionId
        sync()
        return true
      } catch (error) {
        if (request !== generation || !current()) return false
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
