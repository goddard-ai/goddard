import type { WakuClient } from '@waku/client'
import type { FilePosition } from './file-position'

export type GitFileTarget = {
  path: string
  source: 'worktree' | 'head' | 'base'
  ref?: string
  root?: string
  position?: FilePosition
}

export async function gitRoot(client: WakuClient, cwd: string): Promise<string> {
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
  return identity.result.snapshot.repository
}

/** Read on the daemon host so the same view works for local and remote workspaces. */
export async function openGitFile(
  client: WakuClient,
  cwd: string,
  target: GitFileTarget,
): Promise<{ root: string; content: string }> {
  if (target.root && (target.source !== 'worktree' || target.root !== cwd))
    throw new Error('The file belongs to a different workspace.')
  if (target.source === 'base' && (!target.ref || target.ref.startsWith('-')))
    throw new Error('The planned worktree base is unavailable.')
  const root = target.root ?? (await gitRoot(client, cwd))
  const response = await client.request({
    type: 'workspace',
    operation:
      target.source !== 'worktree'
        ? {
            type: 'readFileAtRef',
            cwd: root,
            path: target.path,
            git_ref: target.source === 'base' ? target.ref! : 'HEAD',
          }
        : { type: 'readTextFile', root, relative_path: target.path },
  })
  if (response.type !== 'workspace' || response.result.type !== 'textFile')
    throw new Error('Could not load the file.')
  // Keep a large response from blocking the native view's renderer.
  if (response.result.content.length > 1_000_000)
    throw new Error('This file is too large to preview here.')
  return { root, content: response.result.content }
}

export async function readGitFile(
  client: WakuClient,
  cwd: string,
  target: GitFileTarget,
): Promise<string> {
  return (await openGitFile(client, cwd, target)).content
}

export async function writeGitFile(
  client: WakuClient,
  cwd: string,
  target: GitFileTarget,
  root: string,
  expected: string,
  content: string,
  onDispatch: () => void,
): Promise<void> {
  if (target.source !== 'worktree') throw new Error('A committed file is read-only.')
  const current = await openGitFile(client, cwd, target)
  if (current.root !== root) throw new Error('The checkout changed. Reopen the file before saving.')
  if (current.content !== expected)
    throw new Error('The file changed on disk. Your edits have been kept.')
  onDispatch()
  const result = await client.request({
    type: 'workspace',
    operation: { type: 'writeTextFile', root, relative_path: target.path, content },
  })
  if (result.type !== 'workspace' || result.result.type !== 'ack')
    throw new Error('The daemon did not confirm the save.')
}
