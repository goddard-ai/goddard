import { reportPromptWarning } from './prompt-warning'
import { recordOperation } from './action-journal'
import type { AgentSession, WakuClient } from '@waku/client'

export type MaterializedWorktree = Extract<NonNullable<AgentSession['workspace']>, { kind: 'worktree' }>
export type MaterializedDraftWorktree = { workspace: MaterializedWorktree; projectPath: string }

export type WorktreeOptions = { name?: string | null; syncDefault: boolean; syncBranches: string[] }

export async function createDetachedWorktree(
  client: WakuClient,
  projectPath: string,
  baseBranch: string | null,
  options?: WorktreeOptions,
) {
  const created = await client.request({
    type: 'workspace',
    operation: {
      type: 'createWorktree',
      project_path: projectPath,
      name: options?.name ?? null,
      base_ref: baseBranch,
      sync_default_branch: options?.syncDefault ?? false,
      sync_branches: options?.syncBranches ?? [],
    },
  })
  if (created.type !== 'workspace' || created.result.type !== 'worktreeCreated')
    throw new Error('The daemon could not create the worktree.')
  return created.result.worktree
}

export async function createDraftWorktree(
  client: WakuClient,
  task: AgentSession,
  projectPath: string,
  assertConnection?: () => void,
  options?: WorktreeOptions,
) {
  if (task.workspace?.kind === 'newWorktree') {
    const baseBranch = task.workspace.baseBranch ?? null
    assertConnection?.()
    const worktree = await createDetachedWorktree(client, projectPath, baseBranch, options)
    if (worktree.lfs_skipped)
      reportPromptWarning(client, task.id, { key: 'session.worktree_lfs_skipped' })
    recordOperation(client, task, 'new-worktree')
    task = {
      ...task,
      workspace: {
        kind: 'worktree',
        path: worktree.path,
        name: worktree.name,
        branch: null,
        baseBranch,
      },
    }
  }
  return task
}
