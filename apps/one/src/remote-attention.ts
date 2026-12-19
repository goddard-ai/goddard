import type { AgentSession, Project } from '@waku/client'
import type { WorkspaceCatalogs } from './remote-host-settings'
import { hasUnseenReply } from './unseen-replies'

type Row = ReturnType<WorkspaceCatalogs['remoteSidebarTasks']>[number]

export function remoteAttention(
  catalogs: WorkspaceCatalogs | undefined,
  targets: ReadonlyMap<string, Row>,
) {
  const tasks = new Map<string, AgentSession>()
  const projects = new Map<string, Project>()
  const watermarks: Record<string, number> = {}
  const batches = new Map<string, { identity: object; sessions: AgentSession[] }>()
  let unread = false
  if (catalogs) {
    for (const [hostId, host] of Object.entries(catalogs.hosts)) {
      if (!host.catalog || !('type' in host.catalog)) continue
      for (const project of host.catalog.projects) {
        const id = JSON.stringify([hostId, project.id])
        projects.set(id, { ...project, id } as Project)
      }
    }
    for (const [id, row] of targets) {
      const { hostId, identity, projectId } = row.target
      if (catalogs.identityFor(hostId) !== identity) continue
      const replies = catalogs.repliesFor(identity)
      if (!replies) continue
      const original = row.task as AgentSession
      const batch = batches.get(hostId) ?? { identity, sessions: [] }
      batch.sessions.push(original)
      batches.set(hostId, batch)
      const seen = replies.watermarks[original.id]
      if (seen !== undefined) watermarks[id] = seen
      if (hasUnseenReply(original, replies.watermarks)) unread = true
      if (!row.status)
        tasks.set(id, { ...original, id, project_id: JSON.stringify([hostId, projectId]) })
    }
  }
  return {
    tasks,
    projects: [...projects.values()],
    watermarks,
    unread,
    markAllRead() {
      for (const [hostId, { identity, sessions }] of batches) {
        if (catalogs?.identityFor(hostId) === identity)
          catalogs.repliesFor(identity)?.markAllSeen(sessions)
      }
    },
  }
}
