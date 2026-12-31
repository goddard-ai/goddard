import type { AgentSession, BossEmployee, BossState } from '@waku/client'

export type SidebarRoster = Pick<BossState, 'employees' | 'planning'>
export const employeeGroups = ['planning', 'outcomes', 'errands', 'waiting', 'employees'] as const
export type EmployeeGroup = (typeof employeeGroups)[number]
export type MemberRow = {
  id: string
  task?: AgentSession
  employee?: BossEmployee
  group: EmployeeGroup
  expired: boolean
}

function purpose(employee: BossEmployee): EmployeeGroup {
  if (employee.state === 'queued') return 'waiting'
  if (employee.purpose === 'building') return 'outcomes'
  if (employee.purpose === 'helping') return 'errands'
  return 'employees'
}

function timestamp(employee: BossEmployee, task?: AgentSession) {
  const created = employee.createdAt ?? task?.created_at ?? 0
  if (!employee.expired || !task) return created
  let last: number | undefined
  for (const turn of task.turns) {
    if (turn.completed_at != null && (last == null || turn.completed_at > last))
      last = turn.completed_at
  }
  return last ?? task.last_reply_at ?? created
}

export function sidebarRoster(
  roster: SidebarRoster | null,
  sessions: readonly AgentSession[],
  dismissed: ReadonlySet<string>,
  hostId?: string,
) {
  const rows: MemberRow[] = []
  const managed = new Set<string>()
  if (!roster) return { rows, managed }
  const byId = new Map<string, AgentSession>()
  for (const task of sessions) {
    byId.set(task.id, task)
    // The daemon retains this stamp after the employee leaves the current roster.
    if (task.boss_managed) managed.add(task.id)
  }
  const plans = new Map(roster.planning.map((plan) => [plan.sessionId, plan]))
  function planRow(task: AgentSession) {
    if (!task.planning || task.archived_at != null || task.planning.finalizedAt != null) return
    managed.add(task.id)
    if (plans.get(task.id)?.finalizedAt == null)
      rows.push({ id: task.id, task, group: 'planning', expired: false })
  }
  for (const id of plans.keys()) {
    const task = byId.get(id)
    if (task) planRow(task)
  }
  for (const task of sessions
    .filter((task) => task.planning && !plans.has(task.id))
    .sort((a, b) => a.created_at - b.created_at))
    planRow(task)
  const employees = roster.employees.flatMap((employee) => {
    const id = employee.sessionId
    managed.add(id)
    const task = byId.get(id)
    if (
      employee.expired &&
      (dismissed.has(id) ||
        dismissed.has(JSON.stringify([hostId ?? null, id])) ||
        task?.archived_at != null)
    )
      return []
    return [
      {
        id,
        employee,
        task,
        group: purpose(employee),
        expired: employee.expired,
        time: timestamp(employee, task),
      },
    ]
  })
  employees.sort(
    (a, b) => Number(a.expired) - Number(b.expired) || b.time - a.time || a.id.localeCompare(b.id),
  )
  rows.push(...employees)
  return { rows, managed }
}

// An automatic fold is shared by hosts and lasts only for one all-finished interval.
export function finishedGroups(rosters: readonly MemberRow[][]) {
  const finished = new Set<EmployeeGroup>()
  const live = new Set<EmployeeGroup>()
  for (const rows of rosters) for (const row of rows) (row.expired ? finished : live).add(row.group)
  return employeeGroups.filter((group) => finished.has(group) && !live.has(group))
}

export function rosterSections(
  rows: MemberRow[],
  grouped: boolean,
  collapsed: ReadonlySet<string>,
  reveals: Partial<Record<EmployeeGroup, number>>,
) {
  if (!grouped) return [{ group: null, visible: rows, hidden: [], folded: false }]
  return employeeGroups.flatMap((group) => {
    const members = rows.filter((row) => row.group === group)
    if (!members.length) return []
    const folded = collapsed.has(group)
    const active = members.findIndex((row) => row.expired)
    const count = folded
      ? 0
      : active < 0
        ? members.length
        : active + Math.max(active === 0 ? 1 : 0, reveals[group] ?? 0)
    return [{ group, visible: members.slice(0, count), hidden: members.slice(count), folded }]
  })
}
