import type { AgentSession } from '@waku/client'
import type { GithubProject } from './github-project-owner'

type ProjectsLocation = { kind: 'projects'; id: string; path: string; identity?: object }

export function projectsLocation(project: GithubProject): ProjectsLocation {
  return { kind: 'projects', id: project.key, path: project.path, identity: project.remote?.identity }
}

export function restoreProjectsTarget(entry: ProjectsLocation, enabled: boolean, projects: readonly GithubProject[]) {
  if (!enabled) return
  return projects.find(project => project.key === entry.id && project.path === entry.path &&
    project.remote?.identity === entry.identity)
}

type ArchivedVisit = { projectId: string; at: number; revision: number }
export type LocalInspection = ArchivedVisit & { id: string }

export function localInspectionFor(task: AgentSession): LocalInspection | undefined {
  if (task.archived_at == null || task.side_chat_of || task.friend_peer_id) return
  return { id: task.id, projectId: task.project_id, at: task.archived_at, revision: task.metadata_revision ?? 0 }
}

export function matchesInspection(task: AgentSession, receipt: LocalInspection) {
  return task.id === receipt.id && task.project_id === receipt.projectId && task.archived_at === receipt.at &&
    (task.metadata_revision ?? 0) === receipt.revision && !task.side_chat_of && !task.friend_peer_id
}

export type RemoteHistoryLocation = {
  kind: 'remote'
  id: string
  hostId: string
  identity: object
  inspection?: ArchivedVisit
}

export type DesktopLocation =
  | ProjectsLocation
  | { kind: 'drafts' }
  | { kind: 'automations' }
  | { kind: 'inbox' }
  | { kind: 'terminal'; id: string }
  | { kind: 'task'; id: string; inspection?: LocalInspection }
  | RemoteHistoryLocation

export function sameDesktopLocation(first: DesktopLocation, second: DesktopLocation) {
  if (first.kind === 'drafts' || second.kind === 'drafts') return first.kind === second.kind
  if (first.kind === 'automations' || second.kind === 'automations') return first.kind === second.kind
  if (first.kind === 'inbox' || second.kind === 'inbox') return first.kind === second.kind
  if (first.kind !== second.kind || first.id !== second.id) return false
  if (first.kind === 'projects' || second.kind === 'projects')
    return first.kind === 'projects' && second.kind === 'projects' &&
      first.path === second.path && first.identity === second.identity
  if (first.kind === 'terminal' || second.kind === 'terminal') return true
  if (first.kind === 'remote' && second.kind === 'remote' &&
      (first.hostId !== second.hostId || first.identity !== second.identity)) return false
  return first.inspection?.projectId === second.inspection?.projectId &&
    first.inspection?.at === second.inspection?.at &&
    first.inspection?.revision === second.inspection?.revision
}

type PersistedTaskHistory = { back: string[]; forward: string[] }
type StorageAccess = Pick<Storage, 'getItem' | 'setItem'>
const HISTORY_LIMIT = 100
const historyKey = (scope: string) => 'goddard.one.task-history.v1:' + encodeURIComponent(scope)

export function readDesktopTaskHistory(storage: StorageAccess, scope: string, legacy?: () => unknown) {
  const raw = storage.getItem(historyKey(scope))
  const empty: PersistedTaskHistory = { back: [], forward: [] }
  let value: unknown
  try {
    value = raw === null ? legacy?.() : JSON.parse(raw)
  } catch {
    return empty
  }
  if (!value || typeof value !== 'object') return empty
  const state = value as Record<string, unknown>
  if (raw === null && state.app_state_version !== 1) return empty
  function unpack(entries: unknown) {
    if (!Array.isArray(entries)) return []
    return entries.flatMap((entry: unknown) => {
      const id = raw === null
        ? (entry && typeof entry === 'object' && 'task' in entry ? entry.task : null)
        : entry
      return typeof id === 'string' && id.length > 0 ? [id] : []
    }).slice(-HISTORY_LIMIT)
  }
  return {
    back: unpack(raw === null ? state.navigation_back : state.back),
    forward: unpack(raw === null ? state.navigation_forward : state.forward),
  }
}

export function writeDesktopTaskHistory(storage: StorageAccess, scope: string, history: PersistedTaskHistory) {
  const saved = JSON.stringify(history)
  if (storage.getItem(historyKey(scope)) !== saved) storage.setItem(historyKey(scope), saved)
}

export function createDesktopNavigationHistory(limit = HISTORY_LIMIT) {
  let back: DesktopLocation[] = []
  let forward: DesktopLocation[] = []
  let current: DesktopLocation | null = null
  let pending: { direction: -1 | 1; index: number; entry: DesktopLocation; original?: DesktopLocation } | null = null

  function target(direction: -1 | 1, exists: (entry: DesktopLocation) => boolean) {
    const stack = direction === -1 ? back : forward
    for (let index = stack.length - 1; index >= 0; index--) {
      const entry = stack[index]!
      if ((!current || !sameDesktopLocation(entry, current)) && exists(entry))
        return { direction, index, entry }
    }
    return null
  }
  function push(stack: DesktopLocation[], entry: DesktopLocation) {
    stack.push(entry)
    if (stack.length > limit) stack.shift()
  }

  return {
    // Archiving removes prior visits even if the task is later restored.
    // A pending hop may point past one of the removed entries.
    removeTasks(ids: readonly string[], owner?: { hostId: string; identity: object }) {
      const removed = new Set(ids)
      const keep = (entry: DesktopLocation) => {
        if (entry.kind === 'task') return !!owner || !removed.has(entry.id)
        return entry.kind !== 'remote' || entry.identity !== owner?.identity ||
          entry.hostId !== owner.hostId || !removed.has(entry.id)
      }
      if (pending) {
        const stack = pending.direction === -1 ? back : forward
        if (!keep(pending.entry)) pending = null
        else pending.index = stack.slice(0, pending.index).filter(keep).length
      }
      back = back.filter(keep)
      forward = forward.filter(keep)
      if (current && !keep(current)) current = null
    },
    // Rotation changes the address of a conversation, not its place in
    // history. Preserve both stacks, including an outstanding remote hop.
    rotateBoss(from: DesktopLocation, to: string) {
      if (from.kind === 'drafts' || from.kind === 'automations' || from.kind === 'inbox' || from.kind === 'terminal' || from.kind === 'projects' || from.id === to) return
      const replace = (entry: DesktopLocation) =>
        sameDesktopLocation(entry, from) ? { ...entry, id: to } : entry
      back = back.map(replace)
      forward = forward.map(replace)
      if (current) current = replace(current)
      if (pending && sameDesktopLocation(pending.entry, from)) {
        pending.original ??= pending.entry
        pending.entry = replace(pending.entry)
      }
    },
    restore(history: PersistedTaskHistory, active: DesktopLocation | null) {
      const fromTaskId = (id: string): DesktopLocation => ({ kind: 'task', id })
      back = history.back.slice(-limit).map(fromTaskId)
      forward = history.forward.slice(-limit).map(fromTaskId)
      current = active
      pending = null
    },
    snapshot(includeTask: (id: string) => boolean): PersistedTaskHistory {
      const taskIds = (stack: DesktopLocation[]) =>
        stack.flatMap((entry) => entry.kind === 'task' && !entry.inspection && includeTask(entry.id) ? [entry.id] : [])
      return { back: taskIds(back), forward: taskIds(forward) }
    },
    visit(entry: DesktopLocation) {
      if (current && sameDesktopLocation(entry, current)) return
      const expected = pending
      pending = null
      if (expected && sameDesktopLocation(entry, expected.entry)) {
        const from = expected.direction === -1 ? back : forward
        const to = expected.direction === -1 ? forward : back
        from.splice(expected.index)
        if (current) push(to, current)
      } else if (current) {
        push(back, current)
        forward = []
      }
      current = entry
    },
    canMove(direction: -1 | 1, exists: (entry: DesktopLocation) => boolean) {
      return pending === null && target(direction, exists) !== null
    },
    begin(direction: -1 | 1, exists: (entry: DesktopLocation) => boolean) {
      if (pending) return null
      pending = target(direction, exists)
      return pending?.entry ?? null
    },
    cancel(entry: DesktopLocation) {
      if (pending?.entry === entry || pending?.original === entry) pending = null
    },
  }
}
