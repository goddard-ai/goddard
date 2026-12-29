import type {
  AgentSession,
  BossEmployee,
  BossOutcome,
  BossState,
  EmployeeChain,
  CustomCommandIcon,
  OutcomeAssignment,
} from '@waku/client'

export type GoalRoster = Pick<
  BossState,
  'sessionId' | 'outcomes' | 'employees' | 'retiredEmployees' | 'chains'
> & { personaIcons?: Map<string, CustomCommandIcon> }
export type GoalSession = Pick<
  AgentSession,
  'id' | 'project_id' | 'updated_at' | 'created_at' | 'status' | 'thread_goal' | 'archived_at'
>
export type GoalProject = { id: string; name: string; path: string; label: string }
export const sections = ['pending', 'blocked', 'running', 'finished'] as const
export type GoalSection = (typeof sections)[number]
type Status =
  | 'cancelled'
  | 'complete'
  | 'queued'
  | 'starting'
  | 'failed'
  | 'attention'
  | 'budget_limited'
  | 'finished'
  | 'finishing'
  | 'blocked'
  | 'paused'
  | 'usage_limited'
  | 'needs_input'
  | 'working'
  | 'background'
  | 'active'
  | 'unavailable'
  | 'follow_up'
  | 'waiting'
  | 'not_started'
  | 'open'
  | 'superseded'
  | 'history'
type Members = BossEmployee[]
const attention = new Set<Status>([
  'failed',
  'blocked',
  'attention',
  'needs_input',
  'paused',
  'usage_limited',
  'budget_limited',
  'follow_up',
])
const reports = new Set(['failed', 'exitedMidTurn', 'restarted', 'parkedWork', 'unansweredAsk'])

function memberStatus(member: BossEmployee, session?: GoalSession): Status {
  if (member.cancelled) return 'cancelled'
  if (member.state === 'queued') return 'queued'
  if (member.state === 'dispatching') return 'starting'
  if (session?.status === 'failed') return 'failed'
  const goal = session?.thread_goal?.status
  if (member.state === 'expired' && member.blocker != null) return 'attention'
  if (goal === 'complete') return 'complete'
  if (goal === 'budgetLimited') return 'budget_limited'
  if (member.state === 'expired') return 'finished'
  if (member.state === 'finishing') return 'finishing'
  if (member.blocker != null) return 'attention'
  if (goal === 'blocked' || goal === 'paused') return goal
  if (goal === 'usageLimited') return 'usage_limited'
  if (!session) return 'unavailable'
  if (session.status === 'waiting') return 'needs_input'
  if (session.status === 'connecting') return 'starting'
  return session.status === 'idle' ? 'active' : session.status
}

function unresolved(outcome: BossOutcome, members: Members, chains: EmployeeChain[], now: number) {
  const wait = outcome.waiting
  // A recorded wait acknowledges older evidence. A snooze alone never does.
  const acknowledged = wait && (wait.type === 'dependency' || wait.at > now)
  const newer = (at?: number | null) =>
    !acknowledged || (wait.recordedAt != null && at != null && at > wait.recordedAt)
  if (outcome.completionConflict && newer(outcome.completionConflict.at)) return true
  const roster = new Set<string>()
  for (const member of members) {
    roster.add(member.sessionId)
    if (
      !member.cancelled &&
      newer(member.expiredAt) &&
      (member.blocker != null ||
        (member.state === 'expired' && member.expiry && reports.has(member.expiry.cause)))
    )
      return true
  }
  const latest = new Map(outcome.assignments?.map((item) => [item.session, item]))
  for (const { session, settled } of latest.values()) {
    if (
      !roster.has(session) &&
      settled &&
      (settled.blocked || settled.verdict === 'failed') &&
      newer(settled.at)
    )
      return true
  }
  return chains.some(
    (chain) =>
      chain.status === 'paused' &&
      chain.attention &&
      chain.attention.handledAt == null &&
      newer(chain.attention.raisedAt),
  )
}

function classify(
  outcome: BossOutcome,
  members: Members,
  chains: EmployeeChain[],
  now: number,
  live: BossEmployee | undefined,
  session: GoalSession | undefined,
  queued: number,
  owed: number,
): [GoalSection, Status] {
  if (outcome.state !== 'open')
    return ['finished', outcome.state === 'completed' ? 'complete' : 'cancelled']
  if (live) {
    const status = memberStatus(live, session)
    return [attention.has(status) ? 'blocked' : 'running', status === 'complete' ? 'finishing' : status]
  }
  if (unresolved(outcome, members, chains, now)) return ['blocked', 'blocked']
  if (owed) return ['blocked', 'follow_up']
  if (queued) return ['pending', 'queued']
  const wait = outcome.waiting
  if (wait?.type === 'dependency' || (wait && wait.at > now) || (outcome.snoozedUntil ?? 0) > now)
    return ['pending', 'waiting']
  return ['pending', outcome.assignments?.length ? 'open' : 'not_started']
}

function admission(a: BossEmployee, b: BossEmployee) {
  return (
    Number(!!b.ticket?.forceStart) - Number(!!a.ticket?.forceStart) ||
    (b.ticket?.priority ?? 0) - (a.ticket?.priority ?? 0) ||
    (a.ticket?.sequence ?? 0) - (b.ticket?.sequence ?? 0)
  )
}

export type GoalRow = {
  outcome: BossOutcome
  members: Members
  section: GoalSection
  status: Status
  updated: number
  project?: string
  queuedExtra: number
  owed: number
}

export function goalRows(
  roster: GoalRoster,
  tasks: readonly GoalSession[],
  projects: readonly GoalProject[],
  now: number,
  query: string,
  filter?: string,
) {
  const sessions = new Map(tasks.map((task) => [task.id, task]))
  const byId = new Map(projects.map((project) => [project.id, project]))
  const project = filter ? byId.get(filter) : undefined
  const needle = query.trim().toLowerCase()
  const assigned = new Map<string, Members>()
  const chains = new Map<string, EmployeeChain[]>()
  for (const chain of roster.chains ?? []) {
    const id = chain.request.outcomeId
    if (!chains.has(id)) chains.set(id, [])
    chains.get(id)!.push(chain)
  }
  for (const employee of [...roster.employees, ...roster.retiredEmployees]) {
    const id = employee.assignment?.outcomeId
    if (!id) continue
    if (!assigned.has(id)) assigned.set(id, [])
    assigned.get(id)!.push(employee)
  }
  const groups: Record<GoalSection, GoalRow[]> = { pending: [], blocked: [], running: [], finished: [] }
  for (const outcome of roster.outcomes) {
    if (needle && !outcome.outcome.toLowerCase().includes(needle)) continue
    const members = assigned.get(outcome.id) ?? []
    if (
      project &&
      !members.some((member) => {
        const task = sessions.get(member.sessionId)
        if (task) return task.project_id === project.id
        const ticket = member.ticket?.project
        return ticket === project.name || ticket === project.label || ticket === project.path
      }) &&
      !outcome.assignments?.some((item) => sessions.get(item.session)?.project_id === project.id)
    )
      continue
    const live = members.filter(
      (m) => !m.cancelled && ['dispatching', 'working', 'finishing'].includes(m.state),
    )
    const running = live.find((m) => m.blocker != null) ?? live.at(-1)
    const queued = members.filter((m) => !m.cancelled && m.state === 'queued').sort(admission)
    const speaker = running ?? queued[0]
    const id = speaker?.sessionId ?? outcome.assignments?.at(-1)?.session
    const task = id ? sessions.get(id) : undefined
    const owed = outcome.handoffs?.filter((item) => !item.resolution).length ?? 0
    const [section, status] = classify(
      outcome,
      members,
      chains.get(outcome.id) ?? [],
      now,
      running,
      task,
      queued.length,
      owed,
    )
    if (task?.archived_at != null && (section === 'blocked' || section === 'pending')) continue
    groups[section].push({
      outcome,
      members,
      section,
      status,
      owed,
      project: (task && byId.get(task.project_id)?.label) ?? speaker?.ticket?.project.trim(),
      queuedExtra: Math.max(0, queued.length - Number(speaker?.state === 'queued')),
      updated: Math.max(
        outcome.lastActivityAt,
        outcome.completedAt ?? 0,
        task?.updated_at ?? 0,
        speaker?.queuedAt ?? 0,
        speaker?.expiredAt ?? 0,
      ),
    })
  }
  return sections.flatMap((section) => {
    const rows = groups[section]
    if (!rows.length) return []
    rows.sort(
      (a, b) =>
        (section === 'finished'
          ? b.updated - a.updated
          : Number(attention.has(b.status)) - Number(attention.has(a.status)) ||
            a.outcome.createdAt - b.outcome.createdAt) || a.outcome.id.localeCompare(b.outcome.id),
    )
    const recent = rows
      .filter((row) => now - row.updated <= 86400)
      .slice(0, section === 'finished' ? 5 : rows.length)
    if (!recent.length) recent.push(rows[0]!)
    return [{ section, rows, recent, attention: rows.filter((row) => attention.has(row.status)).length }]
  })
}

export function goalAssignments(row: GoalRow, sessions: ReadonlyMap<string, GoalSession>) {
  const latest = new Map<string, number>()
  const members = new Map(row.members.map((member) => [member.sessionId, member]))
  const history = row.outcome.assignments ?? []
  for (const { session, generation } of history)
    latest.set(session, Math.max(latest.get(session) ?? 0, generation))
  return history
    .flatMap((entry: OutcomeAssignment) => {
      const member = members.get(entry.session)
      const task = sessions.get(entry.session)
      const owed = row.outcome.handoffs?.some(
        (h) => !h.resolution && h.assignment === entry.session && h.attempt === entry.generation,
      )
      if (!owed && entry.settled && entry.generation !== latest.get(entry.session)) return []
      const verdict = entry.settled?.verdict
      const status: Status = owed
        ? 'follow_up'
        : verdict
          ? verdict === 'unavailable'
            ? 'history'
            : verdict
          : member
            ? memberStatus(member, task)
            : 'history'
      return [
        {
          entry,
          member,
          unread:
            !!member?.needsAttention &&
            member.state === 'expired' &&
            (member.attentionViewedAt == null ||
              (member.expiredAt != null && member.attentionViewedAt < member.expiredAt)),
          task,
          status,
          name: entry.identity?.name.trim() || member?.identity.name.trim(),
          job: entry.jobTitle?.trim() || member?.jobTitle.trim(),
          created: member?.createdAt ?? entry.assignedAt ?? task?.created_at ?? 0,
        },
      ]
    })
    .sort((a, b) => b.created - a.created)
}

export function taskHandoffs(
  rows: readonly import('@waku/client').BossTaskHandoff[],
  query: string,
  project?: string,
) {
  const needle = query.trim().toLowerCase()
  const scoped = rows.filter((item) => !project || item.projectId === project)
  const visible = scoped.filter(
    (item) =>
      !needle ||
      item.jobTitle.toLowerCase().includes(needle) ||
      item.outcome?.toLowerCase().includes(needle),
  )
  return {
    visible,
    count: scoped.filter((item) => !item.workspaceUnavailable).length,
    unverified: visible.findIndex((item) => item.workspaceUnavailable),
  }
}

// Same category order as the desktop job-title picker. Explicit employee
// and persona icons take precedence over a whole-word match.
const jobCategories: [CustomCommandIcon, string][] = [
  ['bug', 'bug fix bugfix debug'],
  ['languages', 'translate translation localize localization l10n i18n'],
  ['package', 'dependency dependencies package packaging publish publishing'],
  ['server', 'infrastructure infra deploy deployment daemon server'],
  ['database', 'database databases sql query queries schema schemas'],
  ['terminal', 'implement build migrate refactor'],
  ['search', 'investigate'],
  ['circle_check', 'verify validate smoke'],
  ['beaker', 'test qa'],
  ['git_merge', 'integrate merge land release'],
  ['eye', 'review audit'],
  ['pencil', 'design spec'],
  ['folder_search', 'research analyze'],
  ['file_text', 'write docs'],
  ['lock', 'security privacy'],
  ['gauge', 'measure benchmark perf'],
  ['fork', 'port migrate'],
]
export function employeeJobIcon(
  job: string,
  member?: BossEmployee,
  personas?: ReadonlyMap<string, CustomCommandIcon>,
): CustomCommandIcon {
  if (member?.icon && member.icon !== 'bot') return member.icon
  const persona = member && personas?.get(member.personaId)
  if (persona && persona !== 'bot') return persona
  const words = new Set(job.toLowerCase().split(/[^\p{L}\p{N}]+/u))
  return (
    jobCategories.find(([, terms]) => terms.split(' ').some((term) => words.has(term)))?.[0] ?? 'brain'
  )
}
