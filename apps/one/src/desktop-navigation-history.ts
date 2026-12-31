import type { AgentSession } from '@waku/client'
import type { ProjectBookmark, createProjectBookmarks } from './remote-project-bookmarks'
import type { remoteSwitchRows } from './remote-task-switch'
import type { GithubProject } from './github-project-owner'

type Checkout = { kind: 'projects'; id: string; path: string; identity?: object }

type ProjectsLocation = Checkout | ProjectBookmark
type BookmarkLookup = ReturnType<typeof createProjectBookmarks>['lookup']

export function projectsLocation(project: GithubProject): Checkout {
  return { kind: 'projects', id: project.key, path: project.path, identity: project.remote?.identity }
}

export function restoreProjectsTarget(entry: ProjectsLocation, enabled: boolean, projects: readonly GithubProject[]) {
  if (!enabled || 'bookmark' in entry) return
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
  if (first.kind === 'projects' || second.kind === 'projects') {
    if (first.kind !== 'projects' || second.kind !== 'projects') return false
    if ('bookmark' in first || 'bookmark' in second)
      return 'bookmark' in first && 'bookmark' in second && first.bookmark === second.bookmark
    return first.path === second.path && first.identity === second.identity
  }
  if (first.kind === 'terminal' || second.kind === 'terminal') return true
  if (first.kind === 'remote' && second.kind === 'remote' &&
      (first.hostId !== second.hostId || first.identity !== second.identity)) return false
  return first.inspection?.projectId === second.inspection?.projectId &&
    first.inspection?.at === second.inspection?.at &&
    first.inspection?.revision === second.inspection?.revision
}

type DesktopPage = Extract<DesktopLocation, { kind: 'drafts' | 'automations' | 'inbox' | 'projects' }>
// Existing One histories store bare task IDs. Tagged pages cannot collide with
// those IDs and older builds skip them when reading the same record.
type SavedRemote = { kind: 'remoteTask'; key: string }
type RemoteVisits = ReturnType<typeof remoteSwitchRows>['history']
type StackEntry = DesktopLocation | SavedRemote
type Visit = string | DesktopPage | SavedRemote

function savedRemote(entry: unknown): SavedRemote | undefined {
  if (!entry || typeof entry !== 'object' || !('kind' in entry) || entry.kind !== 'remoteTask' ||
      !('key' in entry) || typeof entry.key !== 'string') return
  try {
    const parts: unknown = JSON.parse(entry.key)
    if (Array.isArray(parts) && parts.length === 2 && typeof parts[0] === 'string' &&
        /^remote-terminal-v1:[a-f0-9]{64}$/.test(parts[0]) && typeof parts[1] === 'string' && parts[1])
      return { kind: 'remoteTask', key: JSON.stringify(parts) }
  } catch {
    // An invalid entry should not discard the rest of either stack.
  }
}

type PersistedTaskHistory = { back: Visit[]; forward: Visit[]; active?: DesktopPage }
type PagePreferences = { automationsEnabled: boolean; githubInbox: boolean; projectsPage: boolean }

function durablePage(entry: DesktopLocation | null, lookup?: BookmarkLookup): DesktopPage | undefined {
  if (entry?.kind === 'drafts' || entry?.kind === 'automations' || entry?.kind === 'inbox')
    return { kind: entry.kind }
  if (entry?.kind === 'projects') {
    if ('bookmark' in entry) return entry
    if (!entry.identity) return { kind: 'projects', id: entry.id, path: entry.path }
    const bookmark = lookup?.(entry)
    if (bookmark) return { kind: 'projects', id: entry.id, bookmark }
  }
}

export function startupPage(history: PersistedTaskHistory, preferences: PagePreferences, projects: readonly GithubProject[]) {
  const page = history.active
  if (page?.kind === 'projects' && !restoreProjectsTarget(page, preferences.projectsPage, projects)) return
  if (page?.kind === 'automations' && !preferences.automationsEnabled) return
  if (page?.kind === 'inbox' && !preferences.githubInbox) return
  return page
}

type StorageAccess = Pick<Storage, 'getItem' | 'setItem'>
const HISTORY_LIMIT = 100
const historyKey = (scope: string) => 'goddard.one.task-history.v1:' + encodeURIComponent(scope)

export function readDesktopTaskHistory(
  storage: StorageAccess,
  scope: string,
  legacy?: () => unknown,
  projects: readonly GithubProject[] = [],
): PersistedTaskHistory {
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
  const local = new Map(projects.filter(project => !project.remote).map(project => [project.id, project]))
  function page(entry: unknown): DesktopPage | undefined {
    if (raw === null) {
      if (entry === 'drafts_page') return { kind: 'drafts' }
      if (entry === 'automations_page') return { kind: 'automations' }
      if (entry === 'inbox') return { kind: 'inbox' }
      if (entry && typeof entry === 'object' && 'projects_page' in entry && typeof entry.projects_page === 'string') {
        const project = local.get(entry.projects_page)
        if (project) return projectsLocation(project)
      }
      return
    }
    if (!entry || typeof entry !== 'object' || !('kind' in entry)) return
    if (entry.kind === 'drafts' || entry.kind === 'automations' || entry.kind === 'inbox')
      return { kind: entry.kind }
    if (entry.kind === 'projects' && 'bookmark' in entry) {
      if ('id' in entry && typeof entry.id === 'string' && entry.id &&
          typeof entry.bookmark === 'string' && /^[a-f0-9]{64}$/.test(entry.bookmark))
        return { kind: 'projects', id: entry.id, bookmark: entry.bookmark }
      return
    }
    if (entry.kind === 'projects' && !('identity' in entry) && 'id' in entry && 'path' in entry &&
        typeof entry.id === 'string' && entry.id && typeof entry.path === 'string' && entry.path)
      return { kind: 'projects', id: entry.id, path: entry.path }
  }
  function unpack(entries: unknown): Visit[] {
    if (!Array.isArray(entries)) return []
    return entries.flatMap((entry: unknown): Visit[] => {
      const id = raw === null
        ? (entry && typeof entry === 'object' && 'task' in entry ? entry.task : null)
        : entry
      if (typeof id === 'string' && id) return [id]
      const location = page(entry) ?? (raw !== null ? savedRemote(entry) : undefined)
      return location ? [location] : []
    }).slice(-HISTORY_LIMIT)
  }
  let active = raw === null ? undefined : page(state.active)
  if (raw === null) {
    // Follow GPUI's restore order. A later surface covers the earlier ones.
    if (state.drafts_page === true) active = { kind: 'drafts' }
    if (state.automations_page === true) active = { kind: 'automations' }
    if (state.inbox_open === true) active = { kind: 'inbox' }
    active = page({ projects_page: state.projects_page }) ?? active
  }
  return {
    back: unpack(raw === null ? state.navigation_back : state.back),
    forward: unpack(raw === null ? state.navigation_forward : state.forward),
    ...(active && { active }),
  }
}

export function writeDesktopTaskHistory(storage: StorageAccess, scope: string, history: PersistedTaskHistory) {
  const saved = JSON.stringify(history)
  if (storage.getItem(historyKey(scope)) !== saved) storage.setItem(historyKey(scope), saved)
}

export function createDesktopNavigationHistory(limit = HISTORY_LIMIT) {
  let back: StackEntry[] = []
  let forward: StackEntry[] = []
  let remotes: RemoteVisits | undefined
  let current: DesktopLocation | null = null
  let pending: { direction: -1 | 1; index: number; entry: DesktopLocation; original?: DesktopLocation } | null = null

  function target(direction: -1 | 1, exists: (entry: DesktopLocation) => boolean) {
    const stack = direction === -1 ? back : forward
    for (let index = stack.length - 1; index >= 0; index--) {
      const entry = stack[index]!
      if (entry.kind === 'remoteTask') continue
      if ((!current || !sameDesktopLocation(entry, current)) && exists(entry))
        return { direction, index, entry }
    }
    return null
  }
  function push(stack: StackEntry[], entry: DesktopLocation) {
    stack.push(entry)
    if (stack.length > limit) stack.shift()
  }

  function retain(keep: (entry: StackEntry) => boolean) {
    if (pending) {
      const stack = pending.direction === -1 ? back : forward
      if (!keep(pending.entry)) pending = null
      else pending.index = stack.slice(0, pending.index).filter(keep).length
    }
    back = back.filter(keep)
    forward = forward.filter(keep)
    if (current && !keep(current)) current = null
  }

  return {
    // Archiving removes prior visits even if the task is later restored.
    // A pending hop may point past one of the removed entries.
    removeTasks(ids: readonly string[], owner?: { hostId: string; identity: object }) {
      const removed = new Set(ids)
      const keep = (entry: StackEntry) => {
        if (entry.kind === 'task') return !!owner || !removed.has(entry.id)
        return entry.kind !== 'remote' || entry.identity !== owner?.identity ||
          entry.hostId !== owner.hostId || !removed.has(entry.id)
      }
      retain(keep)
    },
    // Rotation changes the address of a conversation, not its place in
    // history. Preserve both stacks, including an outstanding remote hop.
    rotateBoss(from: DesktopLocation, to: string) {
      if (from.kind === 'drafts' || from.kind === 'automations' || from.kind === 'inbox' || from.kind === 'terminal' || from.kind === 'projects' || from.id === to) return
      const replace = (entry: DesktopLocation) =>
        sameDesktopLocation(entry, from) ? { ...entry, id: to } : entry
      const rotate = (entry: StackEntry) => entry.kind === 'remoteTask' ? entry : replace(entry)
      back = back.map(rotate)
      forward = forward.map(rotate)
      if (current) current = replace(current)
      if (pending && sameDesktopLocation(pending.entry, from)) {
        pending.original ??= pending.entry
        pending.entry = replace(pending.entry)
      }
    },
    restore(history: PersistedTaskHistory, active: DesktopLocation | null) {
      remotes = undefined
      const fromVisit = (visit: Visit): StackEntry => typeof visit === 'string' ? { kind: 'task', id: visit } : visit
      back = history.back.slice(-limit).map(fromVisit)
      forward = history.forward.slice(-limit).map(fromVisit)
      current = active
      pending = null
    },
    // The local catalog frequently arrives first. Never guess the host from
    // a session ID, or let a late catalog change a pending hop's stack index.
    bindRemoteTasks(index: RemoteVisits) {
      if (remotes === index) return
      remotes = index
      retain(entry => entry.kind !== 'remoteTask' || index.resolve(entry.key) !== null)
      const bind = (entry: StackEntry): StackEntry => {
        if (entry.kind !== 'remoteTask') return entry
        const target = index.resolve(entry.key)
        if (!target) return entry
        const { hostId, identity, sessionId } = target
        return { kind: 'remote', id: sessionId, hostId, identity }
      }
      back = back.map(bind)
      forward = forward.map(bind)
    },
    pendingProjects(lookup: BookmarkLookup) {
      const ids = new Set<string>()
      for (const entry of [...back, ...forward, current])
        if (entry?.kind === 'projects' && ('bookmark' in entry || (entry.identity && !lookup(entry)))) ids.add(entry.id)
      return ids
    },
    bindProjects(resolve: (saved: ProjectBookmark) => GithubProject | null | undefined, resume?: GithubProject | null) {
      let changed = false
      const bind = (entry: StackEntry) => {
        if (entry.kind !== 'projects' || !('bookmark' in entry)) return entry
        const project = resolve(entry)
        if (!project) return entry
        changed = true
        return projectsLocation(project)
      }
      back = back.map(bind)
      forward = forward.map(bind)
      // Late hydration of the active page must not create a visit or clear Forward.
      if (current?.kind === 'projects' && 'bookmark' in current && resume !== undefined) {
        current = resume ? projectsLocation(resume) : null
        changed = true
      }
      return changed
    },
    snapshot(includeTask: (id: string) => boolean, visible: DesktopLocation | null = current, lookup?: BookmarkLookup): PersistedTaskHistory {
      const visits = (stack: StackEntry[]) =>
        stack.flatMap((entry): Visit[] => {
          if (entry.kind === 'task' && !entry.inspection && includeTask(entry.id)) return [entry.id]
          if (entry.kind === 'remoteTask') return [entry]
          if (entry.kind === 'remote') {
            const key = !entry.inspection && remotes?.keyFor(entry.hostId, entry.identity, entry.id)
            return key ? [{ kind: 'remoteTask', key }] : []
          }
          const page = durablePage(entry, lookup)
          return page ? [page] : []
        })
      // The last history entry can outlive its surface, e.g. closing Drafts
      // into an empty workspace. Save only the page still on screen.
      const active = durablePage(visible, lookup)
      return { back: visits(back), forward: visits(forward), ...(active && { active }) }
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
