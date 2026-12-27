import type { TurnDirection } from './transcript-turn-navigation'
import type { AgentSession } from '@waku/client'
import type { TaskAction } from './task-navigation-shortcuts'

/** A batch can outlive its last visible row. Never redirect it to the open task. */
export function taskShortcutTarget(
  action: Exclude<TaskAction, TurnDirection> | 'copy-directory',
  batchSize: number,
  batch: readonly AgentSession[],
  viewed: AgentSession | null,
  remote: boolean,
  terminalFocused: boolean,
) {
  if (action === 'latest-unseen') return 'next'
  if (action === 'park') return batchSize ? null : 'park'
  if (action === 'pin' && terminalFocused) return null
  if (batchSize) return batch.length === batchSize ? batch : null
  if (remote) return 'remote'
  return viewed ? [viewed] : null
}

// Preserve sidebar order and duplicate paths. Two tasks can share a checkout.
export function taskDirectoryText(
  tasks: readonly Pick<AgentSession, 'workspace' | 'project_id'>[],
  projects: ReadonlyMap<string, { path: string }>,
) {
  const paths: string[] = []
  for (const task of tasks) {
    const project = projects.get(task.project_id)
    if (!project) continue
    const path = task.workspace?.kind === 'worktree' ? task.workspace.path : project.path
    if (path) paths.push(path)
  }
  return paths.join('\n')
}
