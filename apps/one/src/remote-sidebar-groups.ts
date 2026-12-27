import type { ProjectName } from './project-display-names'
import { isProjectlessPath } from './projectless'
import type { WorkspaceCatalogs } from './remote-host-settings'

type Row = ReturnType<WorkspaceCatalogs['remoteSidebarTasks']>[number]

export function remoteProjectGroups(
  tasks: Row[],
  hosts: WorkspaceCatalogs['hosts'],
  ordering: 'last_updated' | 'last_created',
  projectName?: ProjectName,
) {
  const projects = new Map<string, string>()
  for (const [hostId, host] of Object.entries(hosts))
    for (const project of host.catalog?.projects ?? [])
      projects.set(
        JSON.stringify([hostId, project.id]),
        projectName?.(project.id, hostId) ?? project.name,
      )
  const groups = new Map<
    string,
    {
      key: string
      name: string
      hostId: string
      projectId: string
      rows: Row[]
      status: Row['status']
    }
  >()
  const timestamp = ({ task }: Row) =>
    ordering === 'last_created' ? task.created_at : (task.last_reply_at ?? task.created_at)
  for (const row of [...tasks].sort((a, b) => timestamp(b) - timestamp(a))) {
    // Explicitly dormant pins stay in the project until restored.
    const { pinned_at, dormant_at, updated_at } = row.task
    if (pinned_at != null && !(dormant_at != null && dormant_at >= updated_at)) continue
    const id = JSON.stringify([row.target.hostId, row.target.projectId])
    const key = 'remote:' + id
    const name = projects.get(id)
    const group = groups.get(key)
    if (group) group.rows.push(row)
    else
      groups.set(key, {
        key,
        hostId: row.target.hostId,
        projectId: row.target.projectId,
        name: name ? `${name} · ${row.hostName}` : row.hostName,
        rows: [row],
        status: row.status,
      })
  }
  // A remote project may only have a parked new-task draft. Keep it reachable
  // without manufacturing a session or turning an offline cache into a task.
  for (const [hostId, host] of Object.entries(hosts)) {
    const catalog = host.catalog
    if (host.phase !== 'connected' || !catalog || !('type' in catalog)) continue
    for (const project of catalog.projects) {
      const key = 'remote:' + JSON.stringify([hostId, project.id])
      if (
        groups.has(key) ||
        project.temporary ||
        project.kind === 'friends' ||
        !project.path ||
        isProjectlessPath(project.path, catalog.projectlessRoot)
      )
        continue
      groups.set(key, {
        key,
        name: (projectName?.(project.id, hostId) ?? project.name) + ' · ' + host.name,
        hostId,
        projectId: project.id,
        rows: [],
        status: null,
      })
    }
  }
  return [...groups.values()]
}

export function visibleRemoteProjects(
  groups: ReturnType<typeof remoteProjectGroups>,
  collapsed: ReadonlySet<string>,
) {
  return groups.flatMap(({ key, rows }) => (collapsed.has(key) ? [] : rows))
}
