export type SidebarHistory = {
  grouping: 'date' | 'project'
  ordering: 'last_updated' | 'last_created'
  projectOrdering: 'recent' | 'manual'
  projectOrder: string[]
}

export const defaultHistory: SidebarHistory = {
  grouping: 'date',
  ordering: 'last_updated',
  projectOrdering: 'recent',
  projectOrder: [],
}

const key = (owner: string) => 'goddard.one.sidebar-history.v1.' + owner

export function readSidebarHistory(
  owner: string,
  fallback: SidebarHistory,
  storage?: Pick<Storage, 'getItem'>,
): SidebarHistory {
  try {
    const saved = JSON.parse((storage ?? localStorage).getItem(key(owner)) ?? 'null')
    if (
      saved &&
      ['date', 'project'].includes(saved.grouping) &&
      ['last_updated', 'last_created'].includes(saved.ordering) &&
      ['manual', 'recent'].includes(saved.projectOrdering) &&
      Array.isArray(saved.projectOrder) &&
      saved.projectOrder.every((id: unknown) => typeof id === 'string')
    )
      return saved
  } catch {
    // Use the read-only desktop state when the override cannot be read.
  }
  return fallback
}

export function writeSidebarHistory(
  owner: string,
  history: SidebarHistory,
  storage?: Pick<Storage, 'setItem'>,
) {
  try {
    ;(storage ?? localStorage).setItem(key(owner), JSON.stringify(history))
  } catch {
    // Keep the selection for this window when persistence is unavailable.
  }
}

type Group = { id: string; starred: boolean } | 'remote' | 'chats'
const localGroups = (groups: readonly Group[]) =>
  groups.flatMap((group) =>
    group === 'remote' ? [] : [group === 'chats' ? { id: 'chats', starred: false } : group],
  )

export function changeSidebarHistory(
  history: SidebarHistory,
  change: Partial<SidebarHistory>,
  groups: readonly Group[],
) {
  if (
    Object.entries(change).every(([key, value]) => history[key as keyof SidebarHistory] === value)
  )
    return history
  const next = { ...history, ...change }
  if (change.projectOrdering === 'manual' && !next.projectOrder.length)
    next.projectOrder = localGroups(groups).map((group) => group.id)
  return next
}

export function moveSidebarGroup(
  history: SidebarHistory,
  groups: readonly Group[],
  id: string,
  destination: -1 | 1 | string,
) {
  if (history.grouping !== 'project' || history.projectOrdering !== 'manual') return history
  const local = localGroups(groups)
  const source = local.find((group) => group.id === id)
  if (!source) return history
  const peers = local.filter((group) => group.starred === source.starred)
  // Pointer drops always insert before a named heading. Keyboard moves
  // use the nearest visible peer and insert after it when moving down.
  const target =
    typeof destination === 'string'
      ? peers.find((group) => group.id === destination)
      : peers[peers.indexOf(source) + destination]
  if (!target || target === source) return history
  const projectOrder = history.projectOrder.filter((entry) => entry !== id)
  if (!projectOrder.includes(target.id)) projectOrder.push(target.id)
  projectOrder.splice(projectOrder.indexOf(target.id) + Number(destination === 1), 0, id)
  if (
    projectOrder.length === history.projectOrder.length &&
    projectOrder.every((entry, index) => entry === history.projectOrder[index])
  )
    return history
  return { ...history, projectOrder }
}

export function sidebarDisclosureKey(key: string, expanded: boolean) {
  return expanded ? key === 'ArrowLeft' : key === 'ArrowRight'
}
