import { FileManager } from 'one/macos/Foundation'
import type { AgentSession, Project, WakuClient } from '@waku/client'

export function localWorkspaceExists(path: string): boolean {
  return FileManager.default.fileExistsAtPath(path)
}

/** Recreate a missing local worktree using its archive or latest turn snapshot. */
export async function restoreMissingWorktree(
  client: WakuClient,
  task: AgentSession,
  project: Project | undefined,
  localDaemon: boolean,
): Promise<AgentSession['workspace']> {
  const workspace = task.workspace
  if (!workspace || workspace.kind !== 'worktree' || !localDaemon) return workspace
  if (workspace.adoptedBy) throw new Error('This worktree belongs to another task.')
  if (FileManager.default.fileExistsAtPath(workspace.path)) return workspace
  if (!project) throw new Error('The task project is unavailable.')
  const archive = `refs/waku/session-${task.id}-archive`
  const hasArchive = await client.request({
    type: 'workspace',
    operation: { type: 'hasRef', cwd: project.path, git_ref: archive },
  })
  if (hasArchive.type !== 'workspace' || hasArchive.result.type !== 'bool')
    throw new Error('Could not check the task workspace snapshot.')
  let baseRef: string | null = archive
  if (!hasArchive.result.value) {
    const turns = await client.request({
      type: 'workspace',
      operation: { type: 'sessionTurnRefs', cwd: project.path, session_id: task.id },
    })
    if (turns.type !== 'workspace' || turns.result.type !== 'turnRefs')
      throw new Error('Could not check the task checkpoints.')
    const latest = turns.result.turn_counts.reduce<number | null>(
      (highest, turn) => (highest == null || turn > highest ? turn : highest),
      null,
    )
    baseRef = latest == null ? null : `refs/waku/session-${task.id}-turn-${latest}`
  }
  const result = await client.request({
    type: 'workspace',
    operation: {
      type: 'ensureWorktree',
      project_path: project.path,
      path: workspace.path,
      branch: workspace.branch ?? null,
      base_ref: baseRef,
    },
  })
  if (result.type !== 'workspace' || result.result.type !== 'worktreeEnsured')
    throw new Error('Could not restore the task worktree.')
  return result.result.created ? { ...workspace, branch: result.result.branch } : workspace
}
