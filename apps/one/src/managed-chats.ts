import { managedMembers, type ManagedMember } from './managed-identity'
import { createAdvice } from './counsel'
import {
  bossRequest,
  reconcileSavedSession,
  type AgentSession,
  type BossIdentity,
  type Project,
  type DaemonSettings,
  type WakuClient,
} from '@waku/client'
import { proxy } from 'onyxia/valtio'

export const counselReviewPrompt =
  'Review my recent sessions and current priorities. Check the relevant transcript endings, including recently archived work. Offer the clearest useful next action with supporting session links, or say there is no clear next step. Respect my previous Later and Dismiss choices, and check results of instructions already sent to Boss.'

export function canReview(task: AgentSession) {
  const last = task.turns.at(-1)
  return (
    !!task.boss_managed &&
    !task.planning &&
    !task.quarantined &&
    task.archived_at == null &&
    task.status === 'idle' &&
    (!last || last.status === 'completed') &&
    !task.queued_messages?.some((message) => !message.source || message.source === 'user')
  )
}

// The daemon checks both experiments for the Counsel view. A cleared chat
// retains its managed stamp, so that flag alone cannot authorize a review.
export async function checkReview(
  client: WakuClient,
  selected: AgentSession,
  current: AgentSession,
) {
  if (
    !canReview(selected) ||
    !canReview(current) ||
    selected.id !== current.id ||
    selected.turns.at(-1)?.id !== current.turns.at(-1)?.id
  )
    throw new Error('The conversation changed before the review.')
  const result = await bossRequest(client, { type: 'counsel', action: { type: 'view' } })
  if (result.type !== 'counsel' || result.state.sessionId !== current.id)
    throw new Error('This is no longer the current Counsel chat.')
}

export type ChatRole = 'boss' | 'counsel'
export type ChatRow = { role: ChatRole; identity: BossIdentity | null; sessionId: string | null }

async function settings(client: WakuClient) {
  const reply = await client.request({ type: 'getSettings' })
  if (reply.type !== 'settings') throw new Error('Could not read chat settings.')
  return reply.settings
}

function enabled(flags: DaemonSettings, role: ChatRole) {
  return flags.boss_experiment_enabled && (role === 'boss' || flags.counsel_experiment_enabled)
}

async function chatRows(client: WakuClient, flags: DaemonSettings) {
  if (!enabled(flags, 'boss')) return { rows: [], counsel: null, members: {} }
  const result = await bossRequest(client, { type: 'view' })
  if (result.type !== 'state') throw new Error('Could not load managed chats.')
  const { identity, sessionId, counsel } = result.state
  const rows: ChatRow[] = [{ role: 'boss', identity, sessionId }]
  if (enabled(flags, 'counsel') && counsel)
    rows.push({ role: 'counsel', identity: counsel.identity, sessionId: counsel.sessionId })
  return {
    rows,
    counsel: enabled(flags, 'counsel') ? counsel : null,
    members: managedMembers(result.state, enabled(flags, 'counsel')),
  }
}

// LoadTaskState deliberately omits the daemon's private Boss project.
// Keep Open's result out of the ordinary project picker and scoped to its client.
const workspaces = new WeakMap<WakuClient, Map<ChatRole, { sessionId: string; project: Project }>>()

export async function managedProject(
  client: WakuClient,
  task: AgentSession,
  current: () => boolean,
) {
  if (!task.boss_managed || task.planning || task.archived_at != null || !current()) return
  const flags = await settings(client)
  if (!client.connected || !current()) return
  const { rows } = await chatRows(client, flags)
  const chat = rows.find((row) => row.sessionId === task.id)
  if (!chat || !current() || !client.connected) return
  const cached = workspaces.get(client)?.get(chat.role)
  if (cached?.sessionId === task.id && cached.project.id === task.project_id) return cached.project
  // A restored selection can predate this connection. Reattach only when
  // the live roster still identifies the exact managed conversation.
  const result = await openManagedChat(client, chat.role, task, current)
  if (result?.session.id === task.id && result.project.id === task.project_id) return result.project
}

export type ClearChat = (role: ChatRole, reset: ChatReset) => Promise<boolean | undefined>
export type ChatReset = { sessionId: string; current: () => boolean }

export async function openManagedChat(
  client: WakuClient,
  role: ChatRole,
  source: Pick<AgentSession, 'provider' | 'model' | 'runtime_mode'>,
  current: () => boolean,
  reset?: ChatReset,
) {
  if (!current() || !client.connected) return
  const flags = await settings(client)
  if (!current() || !client.connected || !enabled(flags, role)) return
  if (reset) {
    // Boss Clear has no session argument. Re-read the active pointer immediately
    // before dispatch, including for a chat that rotated while typing.
    const { rows } = await chatRows(client, flags)
    if (!current() || !client.connected || !reset.current()) return
    if (!rows.some((row) => row.role === role && row.sessionId === reset.sessionId))
      throw new Error('The managed conversation changed before it could be cleared.')
  }
  const action = {
    type: 'open' as const,
    provider: source.provider,
    model: source.model ?? null,
    mode: source.runtime_mode,
  }
  const result = await bossRequest(
    client,
    reset
      ? role === 'boss'
        ? { type: 'clear' }
        : { type: 'counsel', action: { type: 'clear', sessionId: reset.sessionId } }
      : role === 'boss'
        ? action
        : { type: 'counsel', action },
  )

  if (!current() || !client.connected) return
  if (
    result.type !== 'session' ||
    result.session.id === reset?.sessionId ||
    !result.session.boss_managed ||
    result.session.planning ||
    result.session.archived_at != null ||
    result.session.project_id !== result.project.id
  )
    throw new Error('The managed chat is no longer available.')
  let projects = workspaces.get(client)
  if (!projects) workspaces.set(client, (projects = new Map()))
  projects.set(role, { sessionId: result.session.id, project: result.project })
  return result
}

// Opening an existing Boss can return a list projection. Keep resident detail
// only if it belongs to the same workspace and history.
export function mergeChat(sessions: AgentSession[], chat: AgentSession) {
  if (!sessions.some((row) => row.id === chat.id)) return [...sessions, chat]
  return sessions.map((row) => {
    if (row.id !== chat.id) return row
    if (
      row.project_id !== chat.project_id ||
      row.history_generation !== chat.history_generation ||
      JSON.stringify(row.workspace) !== JSON.stringify(chat.workspace)
    )
      return chat
    return reconcileSavedSession(row, chat)
  })
}

export function managedChats(client: WakuClient | null) {
  const state = proxy<{ rows: ChatRow[]; members: Record<string, ManagedMember> }>({
    rows: [],
    members: {},
  })
  let refresh = () => {}
  const advice = createAdvice(client, () => refresh())
  function observe() {
    if (!client) return
    const owner = client
    let flags: DaemonSettings | undefined
    let version = 0
    let stopped = false
    let timer: ReturnType<typeof setTimeout> | undefined
    let pending = false
    let dirty = false
    async function load() {
      if (stopped || !owner.connected) return
      if (pending) {
        dirty = true
        return
      }
      pending = true
      const visit = version
      try {
        const latest = flags ?? (await settings(owner))
        if (stopped || visit !== version) return
        flags = latest
        const { rows, counsel, members } = await chatRows(owner, latest)
        if (stopped || visit !== version) return
        advice.apply(counsel)
        if (JSON.stringify(state.rows) !== JSON.stringify(rows)) state.rows = rows
        if (JSON.stringify(state.members) !== JSON.stringify(members)) state.members = members
      } catch {
        // A transient roster failure should not remove an open chat.
      } finally {
        pending = false
        if (dirty) {
          dirty = false
          schedule()
        }
      }
    }
    function schedule() {
      if (timer || stopped || !owner.connected || (flags && !enabled(flags, 'boss'))) return
      timer = setTimeout(() => {
        timer = undefined
        void load()
      }, 350)
    }
    refresh = () => {
      void load()
    }
    const updates = owner.subscribeSettings((next) => {
      version++
      flags = next
      if (!enabled(next, 'counsel')) advice.apply(null)
      if (!enabled(next, 'boss')) state.members = {}
      else if (!enabled(next, 'counsel')) {
        for (const member of Object.values(state.members))
          if (member.role === 'counsel') delete state.members[member.sessionId]
      }
      state.rows = state.rows.filter((row) => enabled(next, row.role))
      void load()
    })
    const tasks = owner.subscribeTaskState(schedule)
    const connection = owner.subscribeConnectionState((status) => {
      version++
      advice.apply(null)
      state.members = {}
      state.rows = []
      flags = undefined
      if (status === 'connected') void load()
    })
    return () => {
      stopped = true
      advice.apply(null)
      clearTimeout(timer)
      updates()
      tasks()
      connection()
    }
  }
  return { state, advice, observe, refresh: () => refresh() }
}
