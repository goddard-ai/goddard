import type { Project } from '@waku/client'

export function savedProjectOrder(state: {
  sidebar_project_ordering?: unknown
  sidebar_project_order?: unknown
}) {
  return {
    projectOrdering:
      state.sidebar_project_ordering === 'manual' ? ('manual' as const) : ('recent' as const),
    projectOrder: Array.isArray(state.sidebar_project_order)
      ? state.sidebar_project_order.filter((entry): entry is string => typeof entry === 'string')
      : [],
  }
}

// GPUI keeps starred projects in their own tier. Unknown projects retain
// recency order after the saved entries in their tier, including after a sync.
export function sidebarProjectGroups<T extends Pick<Project, 'id' | 'starred'>>(
  projects: readonly T[],
  order: readonly string[],
  latest: (id: string) => number,
  chats: boolean,
  remote: boolean,
): (T | 'chats' | 'remote')[] {
  const positions = new Map(order.map((id, index) => [id, index]))
  const groups: {
    entry: T | 'chats' | 'remote'
    starred: boolean
    position: number
    time: number
  }[] = projects.map((project) => ({
    entry: project,
    starred: project.starred,
    position: positions.get(project.id) ?? order.length,
    time: latest(project.id),
  }))
  // Remote groups have host-scoped IDs. Local saved positions cannot name them.
  if (remote) groups.push({ entry: 'remote', starred: false, position: order.length, time: 0 })
  if (chats)
    groups.push({
      entry: 'chats',
      starred: false,
      position: positions.get('chats') ?? order.length,
      time: 0,
    })
  groups.sort(
    (a, b) => Number(b.starred) - Number(a.starred) || a.position - b.position || b.time - a.time,
  )
  return groups.map((group) => group.entry)
}
