import type { Project, WakuClient } from '@waku/client'
import type { FinderProject } from './finder-project-switcher'
import type { ProjectName } from './project-display-names'
import type { RemoteWorkspace } from './remote-workspace-mount'

type Host = { hostId: string; identity: object }
type Catalogs = Pick<RemoteWorkspace['catalogs'], 'hosts' | 'identityFor' | 'clientFor'>
type ProjectInfo = Pick<Project, 'id' | 'path' | 'name'>
export type GithubProject = ProjectInfo & {
  key: string
  createdAt?: number
  remote?: Host
}
export type GithubDestination = {
  client: WakuClient | null
  remote?: Host
  current(item: { projectId: string; cwd: string }): boolean
}

// Match task-switch project IDs, while keeping the daemon's real ID for RPCs.
export function githubProjects(
  local: readonly (Pick<Project, 'id' | 'path' | 'name' | 'kind'> &
    Partial<Pick<Project, 'created_at'>>)[],
  remote: readonly FinderProject[],
  catalogs: Catalogs | undefined,
  label: ProjectName,
) {
  const projects: GithubProject[] = local
    .filter((p) => p.kind !== 'friends')
    .map((p) => ({
      key: p.id,
      createdAt: p.created_at,
      id: p.id,
      path: p.path,
      name: label(p.id) ?? p.name,
    }))
  if (!catalogs) return projects
  for (const project of remote) {
    if (project.owner.kind !== 'remote' || !project.hostIdentity) continue
    const { hostId } = project.owner
    const host = catalogs.hosts[hostId]
    if (!host || catalogs.identityFor(hostId) !== project.hostIdentity) continue
    projects.push({
      key: JSON.stringify([hostId, project.id]),
      createdAt: project.createdAt,
      id: project.id,
      path: project.path,
      name: (label(project.id, hostId) || project.name || project.path) + ' · ' + host.name,
      remote: { hostId, identity: project.hostIdentity },
    })
  }
  return projects
}

// The Projects picker can point at a different machine from the selected task.
// Re-read live catalog ownership at each asynchronous boundary.
export function remoteGithubDestination(
  project: GithubProject,
  catalogs: Catalogs | undefined,
): GithubDestination {
  const remote = project.remote
  if (!remote) throw new Error('Missing remote project owner.')
  const { hostId, identity } = remote
  function resolve() {
    const host = catalogs?.hosts[hostId]
    if (
      !catalogs ||
      host?.phase !== 'connected' ||
      catalogs.identityFor(hostId) !== identity ||
      !host.catalog?.projects.some(
        (row) => row.id === project.id && row.path === project.path && row.kind !== 'friends',
      )
    )
      return null
    const client = catalogs.clientFor(hostId)
    return client?.connected ? client : null
  }
  const client = resolve()
  return {
    client,
    remote,
    current: (item) =>
      !!client && item.projectId === project.id && item.cwd === project.path && resolve() === client,
  }
}

export function workflowProject(
  projects: readonly GithubProject[],
  destination: GithubDestination,
  item: { projectId: string; cwd: string },
) {
  if (!destination.client?.connected || !destination.current(item)) return
  return projects.find(
    (candidate) =>
      candidate.id === item.projectId &&
      candidate.path === item.cwd &&
      candidate.remote?.hostId === destination.remote?.hostId &&
      candidate.remote?.identity === destination.remote?.identity,
  )
}
