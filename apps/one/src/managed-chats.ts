import {
  employeeRecipients,
  managedMembers,
  type EmployeeRecipient,
  type ManagedMember,
} from './managed-identity'
import { createAdvice } from './counsel'
import {
  bossRequest,
  reconcileSavedSession,
  type AgentSession,
  type BossIdentity,
  type BossState,
  type Project,
  type DaemonSettings,
  type WakuClient,
} from '@waku/client'
import { proxy, ref } from 'onyxia/valtio'
import { createBossPanels, type BossPanels } from './boss-panel-state'
import type { SidebarRoster } from './employee-sidebar'
import type { GoalRoster } from './boss-goals'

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

async function readRoster(client: WakuClient, flags: DaemonSettings) {
  if (!enabled(flags, 'boss')) return null
  const result = await bossRequest(client, { type: 'view' })
  if (result.type !== 'state') throw new Error('Could not load managed chats.')
  return result.state
}

export async function employeeRoster(client: WakuClient) {
  const state = await readRoster(client, await settings(client))
  if (!state || !client.connected) throw new Error('The Boss conversation is unavailable.')
  return state
}

export async function checkManagedQueue(
  client: WakuClient,
  task: AgentSession,
  action: 'boss' | 'remove' | 'steer' | 'employee' = 'boss',
) {
  if (
    !task.boss_managed ||
    task.planning ||
    task.incognito ||
    task.archived_at != null ||
    task.quarantined
  )
    throw new Error('This task cannot accept Boss follow-ups.')
  const roster = await readRoster(client, await settings(client))
  if (action !== 'boss' && client.connected && roster) {
    const active = roster.employees?.some((row) => row.sessionId === task.id)
    const control = roster.employeePromptControls?.[task.id]
    if (
      action === 'remove' &&
      (active || roster.retiredEmployees?.some((row) => row.sessionId === task.id))
    )
      return
    if (active && control?.reason == null && !control?.resumes) return
    if (action === 'employee' || active)
      throw new Error(control?.reason ?? 'The employee is unavailable.')
  }
  if (
    !client.connected ||
    !roster ||
    roster.sessionId !== task.id ||
    roster.identity.id !== task.project_id
  )
    throw new Error('The Boss conversation changed. Check the active chat before continuing.')
}

function chatRows(roster: BossState | null, flags: DaemonSettings) {
  if (!roster) return []
  const { identity, sessionId, counsel } = roster
  const rows: ChatRow[] = [{ role: 'boss', identity, sessionId }]
  if (enabled(flags, 'counsel') && counsel)
    rows.push({ role: 'counsel', identity: counsel.identity, sessionId: counsel.sessionId })
  return rows
}

// LoadTaskState deliberately omits the daemon's private Boss project.
// Keep Open's result out of the ordinary project picker and scoped to its client.
const workspaces = new WeakMap<WakuClient, Map<ChatRole, { sessionId: string; project: Project }>>()

// Employees and Counsel also have boss_managed set. Only the Boss chat
// itself shares the temporary-chat exemption from Git snapshots.
const bossSessions = new WeakMap<WakuClient, string>()

export function capturesGitCheckpoints(client: WakuClient, task: AgentSession) {
  return !task.incognito && task.id !== bossSessions.get(client)
}

export function cachedBossProject(client: WakuClient, identity: string) {
  const project = workspaces.get(client)?.get('boss')?.project
  return client.connected && project?.id === identity ? project : undefined
}

export function cachedManagedProject(client: WakuClient, projectId: string) {
  for (const { project } of workspaces.get(client)?.values() ?? []) {
    if (project.id === projectId) return project
  }
}

export async function managedProject(
  client: WakuClient,
  task: AgentSession,
  current: () => boolean,
  requiredRole?: ChatRole,
) {
  if (!task.boss_managed || task.planning || task.archived_at != null || !current()) return
  const flags = await settings(client)
  if (!client.connected || !current()) return
  const rows = chatRows(await readRoster(client, flags), flags)
  const chat = rows.find((row) => row.sessionId === task.id)
  if (!chat || (requiredRole && chat.role !== requiredRole) || !current() || !client.connected)
    return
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
    const rows = chatRows(await readRoster(client, flags), flags)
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
  if (role === 'boss') bossSessions.set(client, result.session.id)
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

type ChatTask = Pick<
  AgentSession,
  'id' | 'project_id' | 'boss_managed' | 'planning' | 'archived_at'
>

// The durable employee stamp outlives its roster entry. Retired Boss chats
// use the private identity project and must not be labelled as employees.
export function archivedEmployee(task: ChatTask, bossProjectId: string | undefined) {
  return !!bossProjectId && task.archived_at != null && !!task.boss_managed &&
    !task.planning && task.project_id !== bossProjectId
}

// A task catalog can arrive before the Boss document. Only infer a swap
// for an archived chat with a single live sibling in the private project.
export function bossLinkTarget<T extends ChatTask>(
  task: T,
  sessions: readonly T[],
  chats: Pick<ReturnType<typeof managedChats>, 'state' | 'bossTarget'>,
) {
  if (!task.boss_managed || task.planning) return task
  const boss = chats.state.rows.find((row) => row.role === 'boss')
  if (!boss?.identity || task.project_id !== boss.identity.id) return task
  const target = chats.bossTarget(task.id)
  if (target === task.id && task.archived_at == null) return task
  const live = sessions.filter(
    (row) =>
      row.project_id === task.project_id &&
      row.boss_managed &&
      !row.planning &&
      row.archived_at == null &&
      row.id !== task.id,
  )
  if (target !== task.id) return live.find((row) => row.id === target) ?? task
  return live.length === 1 ? live[0]! : task
}

export function managedChats(client: WakuClient | null) {
  const state = proxy<{
    recipients: Record<string, EmployeeRecipient>
    direct: string | null
    employeeSearchDays: number
    rows: ChatRow[]
    members: Record<string, ManagedMember>
    panels: ReturnType<typeof ref<BossPanels>> | null
    roster: ReturnType<typeof ref<SidebarRoster>> | null
    goals: ReturnType<typeof ref<GoalRoster>> | null
  }>({
    recipients: {},
    direct: null,
    employeeSearchDays: 0,
    rows: [],
    members: {},
    panels: null,
    roster: null,
    goals: null,
  })
  const retired = new Set<string>()
  function bossTarget(id: string) {
    if (!retired.has(id)) return id
    return state.rows.find((row) => row.role === 'boss')?.sessionId ?? id
  }
  let refresh = () => {}
  const advice = createAdvice(client, () => refresh())
  function observe(rotated?: (from: string, to: string) => void) {
    if (!client) return
    const owner = client
    let flags: DaemonSettings | undefined
    function publishFlags(next: DaemonSettings | undefined) {
      flags = next
      state.employeeSearchDays = next?.boss_experiment_enabled ? next.employee_chat_search_days ?? 3 : 0
    }
    let accepted: { id: string; revision: number } | undefined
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
        publishFlags(latest)
        let roster = await readRoster(owner, latest)
        if (!roster || stopped || visit !== version) return
        // A delayed document must not bring back a retired Boss session.
        // Counsel decisions advance independently of the Boss revision.
        const { id } = roster.identity
        const previous =
          accepted?.id === id ? state.rows.find((row) => row.role === 'boss')?.sessionId : null
        if (accepted && accepted.id === id) {
          if (accepted.revision > roster.revision) return
          const counsel = advice.state.current
          if (counsel && counsel.revision > roster.counsel.revision) roster = { ...roster, counsel }
        } else if (accepted) {
          retired.clear()
          state.direct = null
          advice.apply(null)
        }
        if (
          accepted?.id !== id ||
          accepted.revision !== roster.revision ||
          state.goals?.sessionId !== roster.sessionId
        ) {
          state.roster = ref<SidebarRoster>({ employees: roster.employees ?? [], planning: roster.planning ?? [] })
          state.goals = ref<GoalRoster>({
            sessionId: roster.sessionId,
            outcomes: roster.outcomes ?? [],
            employees: roster.employees ?? [],
            retiredEmployees: roster.retiredEmployees ?? [],
            chains: roster.chains ?? [],
            personaIcons: new Map(
              (roster.personas ?? []).flatMap((persona) =>
                persona.icon ? [[persona.id, persona.icon] as const] : [],
              ),
            ),
          })
        }
        // Counsel can disappear from the sidebar while its session is still in the catalog.
        const counselId = roster.counsel.sessionId
        if (state.panels?.identity !== id) state.panels = ref(createBossPanels(id, counselId))
        else if (state.panels.counselId !== counselId)
          state.panels = ref({ ...state.panels, counselId })
        if (roster.sessionId) bossSessions.set(owner, roster.sessionId)
        else bossSessions.delete(owner)
        accepted = { id, revision: roster.revision }
        const showCounsel = enabled(latest, 'counsel')
        const rows = chatRows(roster, latest)
        const members = managedMembers(roster, showCounsel)
        const recipients = employeeRecipients(roster)
        if (JSON.stringify(state.recipients) !== JSON.stringify(recipients))
          state.recipients = recipients
        advice.apply(showCounsel ? roster.counsel : null)
        if (JSON.stringify(state.rows) !== JSON.stringify(rows)) state.rows = rows
        if (JSON.stringify(state.members) !== JSON.stringify(members)) state.members = members
        if (!roster.sessionId) retired.clear()
        else if (previous && previous !== roster.sessionId) {
          retired.add(previous)
          retired.delete(roster.sessionId)
          rotated?.(previous, roster.sessionId)
        }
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
      publishFlags(next)
      if (!enabled(next, 'counsel')) advice.apply(null)
      if (!enabled(next, 'boss')) {
        accepted = undefined
        retired.clear()
        state.direct = null
        state.recipients = {}
        state.members = {}
        workspaces.delete(owner)
        bossSessions.delete(owner)
        state.panels = null
        state.roster = null
        state.goals = null
      } else if (!enabled(next, 'counsel')) {
        for (const member of Object.values(state.members))
          if (member.role === 'counsel') delete state.members[member.sessionId]
      }
      state.rows = state.rows.filter((row) => enabled(next, row.role))
      void load()
    })
    const tasks = owner.subscribeTaskState(schedule)
    const connection = owner.subscribeConnectionState((status) => {
      version++
      if (status !== 'connected') {
        workspaces.delete(owner)
        bossSessions.delete(owner)
      }
      accepted = undefined
      retired.clear()
      advice.apply(null)
      state.direct = null
      state.recipients = {}
      state.members = {}
      state.panels = null
      state.roster = null
      state.goals = null
      state.rows = []
      publishFlags(undefined)
      if (status === 'connected') void load()
    })
    return () => {
      stopped = true
      retired.clear()
      advice.apply(null)
      clearTimeout(timer)
      updates()
      tasks()
      connection()
    }
  }
  return { state, advice, observe, bossTarget, refresh: () => refresh() }
}
