import type { ProjectName } from './project-display-names'
import type { AgentSession, Project } from '@waku/client'
import { paletteTaskMatch } from './palette-task-search'
import type { RemotePaletteTask } from './remote-palette'
import { sidebarTaskVisible } from './sidebar-tasks'

// Unarchive spans all projects, even when the sidebar is focused on one.
export function unarchiveResults(
  query: string,
  tasks: readonly AgentSession[],
  projects: readonly Project[],
  remoteTasks: ReadonlyMap<string, RemotePaletteTask>,
  projectName?: ProjectName,
) {
  const byId = new Map(projects.map((project) => [project.id, project]))
  const results = []
  for (const task of tasks) {
    if (
      task.archived_at == null ||
      task.boss_managed ||
      task.friend_peer_id ||
      !sidebarTaskVisible({ ...task, archived_at: null })
    )
      continue
    const remote = remoteTasks.get(task.id)
    const project = byId.get(task.project_id)
    const { label, detail, rank } = paletteTaskMatch(query, task, project, remote, projectName)
    if (rank != null)
      results.push({ id: task.id, label, detail, rank, recency: task.archived_at, remote })
  }
  return results.sort((a, b) => b.rank - a.rank || b.recency - a.recency).slice(0, 20)
}
