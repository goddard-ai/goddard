import type { ProjectName } from './project-display-names'
import type { AgentSession, Project } from '@waku/client'
import { fuzzyScore } from '@waku/client/fuzzy-search'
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
    const label =
      task.title.trim() && task.title !== 'New task'
        ? task.title
        : task.auto_title?.trim() || 'New Task'
    const workspace = task.workspace
    const checkout = workspace?.kind === 'worktree' ? workspace : null
    const name = workspace?.kind === 'newWorktree' ? workspace.baseBranch : checkout?.name
    const folder =
      remote?.projectLabel ?? remote?.project ?? projectName?.(task.project_id) ?? project?.name
    const detail = [remote?.detail ?? folder, name && '#' + name].filter(Boolean).join(' · ')
    const rank = fuzzyScore(
      query,
      [
        label,
        folder,
        remote?.projectPath ?? project?.path,
        checkout?.path,
        name,
        checkout?.branch,
        task.provider,
        task.model,
        'task session chat conversation',
      ]
        .filter(Boolean)
        .join(' '),
    )
    if (rank != null)
      results.push({ id: task.id, label, detail, rank, recency: task.archived_at, remote })
  }
  return results.sort((a, b) => b.rank - a.rank || b.recency - a.recency).slice(0, 20)
}
