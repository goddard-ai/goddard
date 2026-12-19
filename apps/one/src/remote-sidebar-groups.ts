import type { WorkspaceCatalogs } from './remote-host-settings'

type Row = ReturnType<WorkspaceCatalogs['remoteSidebarTasks']>[number]

export function remoteProjectGroups(
  tasks: Row[],
  hosts: WorkspaceCatalogs['hosts'],
  ordering: 'last_updated' | 'last_created',
) {
  const projects = new Map<string, string>()
  for (const [hostId, host] of Object.entries(hosts))
    for (const project of host.catalog?.projects ?? [])
      projects.set(JSON.stringify([hostId, project.id]), project.name)
  const groups = new Map<
    string,
    { key: string; name: string; rows: Row[]; status: Row['status'] }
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
        name: name ? `${name} · ${row.hostName}` : row.hostName,
        rows: [row],
        status: row.status,
      })
  }
  return [...groups.values()]
}

export function visibleRemoteProjects(
  groups: ReturnType<typeof remoteProjectGroups>,
  collapsed: ReadonlySet<string>,
) {
  return groups.flatMap(({ key, rows }) => (collapsed.has(key) ? [] : rows))
}
