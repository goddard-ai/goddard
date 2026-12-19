import type { AgentSession } from '@waku/client'
import type { WorkspaceCatalogs } from './remote-host-settings'
import type { RemoteTaskTarget } from './desktop-workspace-catalogs'

type Row = ReturnType<WorkspaceCatalogs['remoteSidebarTasks']>[number]
export type RemotePaletteTask = {
  task: AgentSession
  target: RemoteTaskTarget
  project?: string
  detail: string
}

// Scoped IDs only participate in local ranking. Preserve the original host
// identity for selection and keep these rows out of daemon message searches.
export function remotePaletteTasks(
  catalogs: WorkspaceCatalogs | undefined,
  targets: ReadonlyMap<string, Row>,
) {
  const result = new Map<string, RemotePaletteTask>()
  if (!catalogs) return result
  const names = new Map<string, string>()
  for (const [hostId, host] of Object.entries(catalogs.hosts))
    for (const project of host.catalog?.projects ?? [])
      names.set(JSON.stringify([hostId, project.id]), project.name)
  for (const [id, row] of targets) {
    const { hostId, projectId, identity } = row.target
    if (catalogs.identityFor(hostId) !== identity) continue
    const scopedProject = JSON.stringify([hostId, projectId])
    const project = names.get(scopedProject)
    result.set(id, {
      task: { ...row.task, id, project_id: scopedProject } as AgentSession,
      target: row.target,
      project,
      detail: [project, row.hostName, row.status].filter(Boolean).join(' · '),
    })
  }
  return result
}
