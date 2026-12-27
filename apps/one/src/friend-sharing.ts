import type { FriendsState, Project, SyncLinkInfo } from '@waku/client'

export type ShareProject = Pick<Project, 'id' | 'path' | 'name' | 'temporary'>

export function sharingRows(
  projects: readonly ShareProject[],
  state: Pick<FriendsState, 'sharedProjects' | 'incomingShares' | 'syncLinks'>,
  nodeId: string,
) {
  const shared = new Map(
    state.sharedProjects.filter((s) => s.peerId === nodeId).map((s) => [s.repoPath, s]),
  )
  const local = projects.filter((p) => !p.temporary)
  const groups = new Map<string, Map<string, string[]>>()
  for (const project of local) {
    let group = groups.get(project.name)
    if (!group) {
      group = new Map()
      groups.set(project.name, group)
    }
    group.set(project.path, [...project.path.split('/').filter(Boolean).slice(0, -1), project.name])
  }
  const labels = new Map<string, string>()
  for (const group of groups.values()) {
    if (group.size < 2) continue
    const paths = [...group.values()]
    const limit = Math.max(...paths.map((parts) => parts.length))
    let depth = 2
    while (
      depth < limit &&
      new Set(paths.map((parts) => parts.slice(-depth).join('/'))).size < group.size
    )
      depth++
    for (const [path, parts] of group) labels.set(path, parts.slice(-depth).join('/'))
  }
  return {
    local: local.map((p) => ({
      project: p,
      label: labels.get(p.path) ?? p.name,
      share: shared.get(p.path),
    })),
    incoming: state.incomingShares.filter((s) => s.peerId === nodeId),
    links: state.syncLinks.filter((s) => s.peerId === nodeId),
  }
}

export function syncChange(link: SyncLinkInfo, branch?: string) {
  const { id: linkId, enabledBranches, autoPush } = link
  if (branch === undefined)
    return { type: 'setFriendSyncConfig' as const, linkId, enabledBranches, autoPush: !autoPush }
  const enabled = new Set(enabledBranches)
  if (enabled.has(branch) && link.pausedBranches.includes(branch))
    return { type: 'friendSyncNow' as const, linkId, branch }
  if (!enabled.delete(branch)) enabled.add(branch)
  return {
    type: 'setFriendSyncConfig' as const,
    linkId,
    autoPush,
    enabledBranches: [...enabled].sort(),
  }
}
