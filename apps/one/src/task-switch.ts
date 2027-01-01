import type { TaskMovement } from './task-navigation-shortcuts'
import type { AgentSession } from '@waku/client'
import { desktopTaskCanRestore } from './desktop-task-selection'
import { sidebarTaskTimestamp, sidebarTaskVisible } from './sidebar-tasks'

const key = (scope: string) => 'goddard.one.recent-tasks.v1:' + encodeURIComponent(scope)

export function recentTasks(
  storage: Pick<Storage, 'getItem'>,
  scope: string,
  legacy?: () => unknown,
) {
  const raw = storage.getItem(key(scope))
  const state = raw === null ? legacy?.() : null
  const ids: unknown =
    raw !== null
      ? JSON.parse(raw)
      : state &&
          typeof state === 'object' &&
          'app_state_version' in state &&
          state.app_state_version === 1 &&
          'recent_sessions' in state
        ? state.recent_sessions
        : []
  return Array.isArray(ids)
    ? [...new Set(ids.filter((id): id is string => typeof id === 'string'))]
    : []
}

export function saveRecentTasks(
  storage: Pick<Storage, 'getItem' | 'setItem'>,
  scope: string,
  recent: string[],
  tasks: readonly AgentSession[],
) {
  const allowed = new Set(
    tasks
      .filter((task) => !task.boss_managed && desktopTaskCanRestore(task))
      .map((task) => task.id),
  )
  // Remote catalogs can arrive after the first local selection. Carry forward
  // only previously persisted remote entries, never a private in-memory visit.
  const known = new Set(tasks.map((task) => task.id))
  let previous: Set<string>
  try {
    previous = new Set(recentTasks(storage, scope))
  } catch (error) {
    if (!(error instanceof SyntaxError)) throw error
    // An unreadable list was already reported at restore. Let the next visit repair it.
    previous = new Set()
  }
  // Only the head is a new visit. Another window can have changed the
  // persisted order since this switcher loaded its in-memory history.
  const order = recent.length ? new Set([recent[0]!, ...previous, ...recent]) : new Set<string>()
  const saved = [...order].filter(
    (id) =>
      allowed.has(id) ||
      (id.startsWith('["remote-terminal-v1:') && !known.has(id) && previous.has(id)),
  )
  storage.setItem(key(scope), JSON.stringify(saved))
}

export type TaskCursor = { ids: string[]; index: number; original: string | null }

export function switchable(task: AgentSession, dormant: (task: AgentSession) => boolean) {
  return !task.boss_managed && sidebarTaskVisible(task) && !dormant(task)
}

export function taskCursor(
  tasks: readonly AgentSession[],
  dormant: (task: AgentSession) => boolean,
  recent: string[],
  original: string | null,
  reverse: boolean,
): TaskCursor | null {
  const candidates = tasks.filter((task) => switchable(task, dormant))
  const available = new Set(candidates.map((task) => task.id))
  const ids: string[] = []
  function add(id: string) {
    if (ids.length < 10 && available.delete(id)) ids.push(id)
  }
  if (original) add(original)
  for (const id of recent) {
    if (ids.length === 10) break
    add(id)
  }
  if (ids.length < 10) {
    candidates.sort((a, b) => sidebarTaskTimestamp(b) - sidebarTaskTimestamp(a))
    for (const task of candidates) add(task.id)
  }
  if (!ids.length) return null
  const index = reverse ? ids.length - 1 : ids[0] === original && ids.length > 1 ? 1 : 0
  return { ids, index, original }
}

// Keep the opening order while Control is held. If the highlighted row
// disappears, prefer its next surviving neighbor, then the previous one.
export function reconcileTaskCursor(
  cursor: TaskCursor,
  tasks: ReadonlyMap<string, AgentSession>,
  dormant: (task: AgentSession) => boolean,
): TaskCursor | null {
  let index = 0
  const ids = cursor.ids.filter((id, position) => {
    const task = tasks.get(id)
    if (!task || !switchable(task, dormant)) return false
    if (position < cursor.index) index++
    return true
  })
  if (!ids.length) return null
  if (ids.length === cursor.ids.length) return cursor
  return { ...cursor, ids, index: Math.min(index, ids.length - 1) }
}

export function moveTaskCursor(cursor: TaskCursor, action: TaskMovement) {
  const count = cursor.ids.length
  const index =
    action === 'first'
      ? 0
      : action === 'last'
        ? count - 1
        : (cursor.index + (action === 'backward' ? count - 1 : 1)) % count
  return { ...cursor, index }
}

export function confirmTask(
  cursor: TaskCursor,
  current: string | null,
  tasks: readonly AgentSession[],
  dormant: (task: AgentSession) => boolean,
  pointer = false,
) {
  if (!pointer && current !== cursor.original) return
  return tasks.find((task) => task.id === cursor.ids[cursor.index] && switchable(task, dormant))?.id
}

export function projectVisitOrder(
  selected: string | undefined,
  sessions: readonly AgentSession[],
  recent: string[],
) {
  const byTask = new Map(sessions.map((task) => [task.id, task.project_id]))
  const order = new Set(
    [selected, ...recent.map((id) => byTask.get(id))].filter((id): id is string => !!id),
  )
  return new Map(Array.from(order, (id, i) => [id, i]))
}
