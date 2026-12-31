import type { ProjectName } from './project-display-names'
import type { AgentSession, WakuClient } from '@waku/client'
import type { WorkspaceCatalogs } from './remote-host-settings'
import type { RemoteTaskTarget } from './desktop-workspace-catalogs'

type Row = ReturnType<WorkspaceCatalogs['remoteSidebarTasks']>[number]
export type RemotePaletteTask = {
  client: WakuClient | null
  task: AgentSession
  target: RemoteTaskTarget
  projectLabel?: string
  project?: string
  projectPath?: string
  detail: string
}

// A cached routing row has no archive metadata. Only a confirmed catalog
// can supply the revision needed to restore an ordinary archived task.
export function remoteTaskVisit(
  hostId: string,
  identity: object,
  task: Pick<AgentSession, 'id' | 'project_id' | 'archived_at' | 'metadata_revision' |
    'boss_managed' | 'friend_peer_id' | 'side_chat_of'>,
  mode: 'visit' | 'inspect' = 'visit',
): RemoteTaskTarget {
  const target = { hostId, identity, projectId: task.project_id, sessionId: task.id }
  if (task.archived_at == null || task.friend_peer_id || task.side_chat_of) return target
  if (mode === 'inspect' || task.boss_managed)
    return { ...target, inspection: { at: task.archived_at, revision: task.metadata_revision ?? 0 } }
  return { ...target, archive: { at: task.archived_at, revision: task.metadata_revision ?? 0 } }
}

// Scoped IDs only participate in local ranking. Preserve the original host
// identity for selection and use original task IDs on the wire.
export function remotePaletteTasks(
  catalogs: WorkspaceCatalogs | undefined,
  targets: ReadonlyMap<string, Row>,
  projectName?: ProjectName,
) {
  const result = new Map<string, RemotePaletteTask>()
  if (!catalogs) return result
  const projects = new Map<string, { name: string; path: string }>()
  for (const [hostId, host] of Object.entries(catalogs.hosts))
    for (const project of host.catalog?.projects ?? [])
      projects.set(JSON.stringify([hostId, project.id]), project)
  const rows = new Map(targets)
  for (const row of catalogs.remoteSidebarTasks('archived'))
    rows.set(JSON.stringify([row.target.hostId, row.task.id]), row)
  for (const [id, row] of rows) {
    const { hostId, projectId, identity } = row.target
    if (catalogs.identityFor(hostId) !== identity) continue
    const scopedProject = JSON.stringify([hostId, projectId])
    const metadata = projects.get(scopedProject)
    const project = metadata?.name
    const projectLabel = projectName?.(projectId, hostId) ?? project
    result.set(id, {
      task: { ...row.task, id, project_id: scopedProject } as AgentSession,
      client: row.status ? null : catalogs.clientFor(hostId),
      target: row.task.archived_at == null ? row.target : remoteTaskVisit(hostId, identity, row.task),
      project,
      projectLabel,
      projectPath: metadata?.path,
      detail: [projectLabel, row.hostName, row.status].filter(Boolean).join(' · '),
    })
  }
  return result
}
