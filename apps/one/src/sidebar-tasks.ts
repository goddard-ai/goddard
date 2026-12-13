import type { AgentSession } from '@waku/client'

/** Metadata edits do not move a task ahead of newer conversation activity. */
export function sidebarTaskTimestamp(
  session: AgentSession,
  ordering: 'last_updated' | 'last_created' = 'last_updated',
): number {
  return ordering === 'last_created'
    ? session.created_at
    : (session.last_reply_at ?? session.created_at)
}

export const sidebarDateLabels = [
  'Today',
  'Yesterday',
  'Last 7 days',
  'Last 30 days',
  'This year',
  'More',
] as const

/** Busy tasks stay in Today; settled tasks use the desktop's local day boundary. */
export function sidebarDateGroup(session: AgentSession, now: Date, dayStartHour: number): number {
  if (['connecting', 'working', 'waiting', 'background'].includes(session.status)) return 0
  const timestamp = sidebarTaskTimestamp(session)
  const date = new Date(timestamp * 1000)
  if (Number.isNaN(date.getTime())) return 0
  const workDate = (value: Date) =>
    Date.UTC(
      value.getFullYear(),
      value.getMonth(),
      value.getDate() - (value.getHours() < dayStartHour ? 1 : 0),
    )
  const difference = Math.round((workDate(now) - workDate(date)) / 86_400_000)
  if (difference <= 0) return 0
  if (difference === 1) return 1
  const age = Math.max(0, Math.floor((now.getTime() / 1000 - timestamp) / 86400))
  if (age <= 6) return 2
  if (age <= 29) return 3
  return date.getFullYear() === now.getFullYear() ? 4 : 5
}

/** Match the desktop's ordinary task visibility for locally known sessions. */
export function sidebarTaskVisible(session: AgentSession): boolean {
  const started =
    session.detail_loaded === false ||
    session.turns.length > 0 ||
    session.messages.length > 0 ||
    session.provider_cursor != null
  return (
    started &&
    session.archived_at == null &&
    session.side_chat_of == null &&
    session.planning?.finalizedAt == null
  )
}

/** Match the desktop's explicit sweep and inactivity rules. */
export function sidebarTaskDormant(
  session: AgentSession,
  now: number,
  afterDays: number | null,
): boolean {
  if (session.dormant_at != null && session.dormant_at >= session.updated_at) return true
  if (afterDays == null || session.pinned_at != null) return false
  if (['connecting', 'working', 'waiting', 'background'].includes(session.status)) return false
  if (session.dormant_exempt_until != null && session.dormant_exempt_until > now) return false
  return Math.max(0, now - sidebarTaskTimestamp(session)) >= afterDays * 86400
}

/** Keep recent or busy tasks and fill the minimum with older tasks in display order. */
export function sidebarOlderTasks(
  tasks: readonly AgentSession[],
  ordering: 'last_updated' | 'last_created',
  now: number,
  expanded: boolean,
  minimum: number,
): { tasks: AgentSession[]; hidden: number } {
  const alwaysVisible = (task: AgentSession) =>
    ['connecting', 'working', 'waiting', 'background'].includes(task.status) ||
    sidebarTaskTimestamp(task, ordering) + 86400 > now
  let olderSlots = Math.max(0, minimum - tasks.filter(alwaysVisible).length)
  const visible = tasks.filter((task) => {
    if (expanded || alwaysVisible(task)) return true
    if (olderSlots === 0) return false
    olderSlots--
    return true
  })
  return { tasks: visible, hidden: tasks.length - visible.length }
}
