import type { WakuClient } from '@waku/client'

export type GitFileTarget = { path: string; source: 'worktree' | 'head' }

/** Read on the daemon host so the same view works for local and remote workspaces. */
export async function readGitFile(
  client: WakuClient,
  cwd: string,
  target: GitFileTarget,
): Promise<string> {
  const identity = await client.request({
    type: 'workspace',
    operation: { type: 'inspectBranchMetadata', cwd, identity_only: true },
  })
  if (
    identity.type !== 'workspace' ||
    identity.result.type !== 'branchMetadata' ||
    !identity.result.snapshot?.repository
  )
    throw new Error('Could not find the Git checkout.')
  const root = identity.result.snapshot.repository
  const response = await client.request({
    type: 'workspace',
    operation:
      target.source === 'head'
        ? { type: 'readFileAtRef', cwd: root, path: target.path, git_ref: 'HEAD' }
        : { type: 'readTextFile', root, relative_path: target.path },
  })
  if (response.type !== 'workspace' || response.result.type !== 'textFile')
    throw new Error('Could not load the file.')
  // Keep a large response from blocking the native view's renderer.
  if (response.result.content.length > 1_000_000)
    throw new Error('This file is too large to preview here.')
  return response.result.content
}
