import type { AgentSession, WakuClient } from '@waku/client'
import { proxy, readonly, subscribe } from 'onyxia/valtio'
import type { FindMatch } from './live-transcript-find'
import type { TranscriptPosition } from './transcript-position'
import type { InputDraft } from './input-draft'
import type { RemoteTaskTarget } from './desktop-workspace-catalogs'
import { bindAttention, createLiveRuntimeStore } from './live-runtime-store'
import { createTranscriptStore } from './transcript-store'

export type DraftWorktree =
  | { kind: 'local'; path?: never }
  | { kind: 'newWorktree'; baseBranch: string; path?: never }
  | Extract<NonNullable<AgentSession['workspace']>, { kind: 'worktree' }>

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
  function answersFor(identity: object) {
    let drafts = inputDrafts.get(identity)
    if (!drafts) {
      drafts = new Map()
      inputDrafts.set(identity, drafts)
    }
    return drafts
  }
  const transcript = createTranscriptStore()
  // Explicit message navigation survives a dropped transport. Parked reading
  // positions belong to the view and must never replace this selection.
  const landingTranscript = createTranscriptStore()
  let landingTarget: string | FindMatch | undefined
  let landingSequence = 0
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

  function clearLanding() {
    landingTarget = undefined
    state.landing = null
    landingTranscript.clear()
  }

  function openLanding(target: string | FindMatch) {
    if (!client || !selected) return
    landingTarget = target
    state.landing = {
      visit: ++landingSequence,
      messageId: typeof target === 'string' ? target : target.entryId,
    }
    void landingTranscript.open(client, selected.sessionId, target)
  }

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
    clearLanding()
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
      landingTranscript.clear()
      client = current.client
      state.offline = !client
      if (client) {
        void transcript.open(client, selected.sessionId)
        if (landingTarget) void landingTranscript.open(client, selected.sessionId, landingTarget)
      }
    }
    if (client && !selected.inspection) void live.open(client, current.task as AgentSession)
  }

  const unsubscribe = subscribe(hosts, sync, true)
  return {
    state: readonly(state),
    get inspection() {
      return selected?.inspection
        ? { identity: selected.identity, client, receipt: selected.inspection, projectId: selected.projectId }
        : null
    },
    transcript,
    landingTranscript,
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
    answersFor,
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
      return {
        drafts: answersFor(owner.identity),
        ...bindAttention(live, () => selected === owner && client === transport && transport.connected),
      }
    },
    reveal(target: string | FindMatch, current: () => boolean) {
      if (current()) openLanding(target)
    },
    consumeLanding(visit: number) {
      if (state.landing?.visit === visit) clearLanding()
    },
    async select(target: RemoteTaskTarget, messageId?: string, current = () => true) {
      if (disposed || !current()) return false
      const request = ++generation
      state.connecting = true
      try {
        const opened = await connect(target)
        if (request !== generation || !current() || resolve(target)?.client !== opened.client)
          return false
        if (selected?.identity !== target.identity || selected?.sessionId !== target.sessionId ||
            !!selected?.inspection !== !!target.inspection)
          client = null
        clearLanding()
        draftCurrent = null
        state.draftProjectId = null
        state.draftWorktree = null
        state.draftIncognitoId = null
        selected = target
        state.hostId = target.hostId
        state.sessionId = target.sessionId
        sync()
        if (messageId) openLanding(messageId)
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
