import type { WakuClient } from '@waku/client'
import type { FilePosition } from './file-position'
import { maxEditableFileUnits } from './file-size-limit'

export type GitFileTarget = {
  path: string
  source: 'worktree' | 'head' | 'base'
  ref?: string
  linked?: boolean
  root?: string
  position?: FilePosition
  wireframeRequest?: string
}

export async function gitRoot(client: WakuClient, cwd: string): Promise<string> {
  const root = await inspectGitRoot(client, cwd)
  if (!root) throw new Error('Could not find the Git checkout.')
  return root
}

export async function inspectGitRoot(client: WakuClient, cwd: string): Promise<string | null> {
  const identity = await client.request({
    type: 'workspace',
    operation: { type: 'inspectBranchMetadata', cwd, identity_only: true },
  })
  if (identity.type !== 'workspace' || identity.result.type !== 'branchMetadata')
    throw new Error('Could not find the Git checkout.')
  if (identity.result.snapshot === null) return null
  if (!identity.result.snapshot?.repository) throw new Error('Could not find the Git checkout.')
  return identity.result.snapshot.repository
}

/** Read on the daemon host so the same view works for local and remote workspaces. */
export async function openGitFile(
  client: WakuClient,
  cwd: string,
  target: GitFileTarget,
): Promise<{ root: string; content: string; origin: 'worktree' | 'head' | 'base' | 'linked' }> {
  if (target.root && (target.source !== 'worktree' || target.root !== cwd))
    throw new Error('The file belongs to a different workspace.')
  if (target.source === 'base' && (!target.ref || target.ref.startsWith('-')))
    throw new Error('The planned worktree base is unavailable.')
  const root = target.root ?? (await gitRoot(client, cwd))
  async function untracked() {
    const response = await client.request({
      type: 'workspace',
      operation: { type: 'inspectGitPanel', cwd: root, base: null },
    })
    if (
      response.type !== 'workspace' ||
      response.result.type !== 'gitPanel' ||
      !response.result.snapshot
    )
      throw new Error('Could not check the linked project file.')
    return response.result.snapshot.unstaged.some(
      (file) => file.path === target.path && file.untracked,
    )
  }
  const linked = target.source === 'base' && target.linked && (await untracked())
  const response = await client.request({
    type: 'workspace',
    operation:
      target.source !== 'worktree' && !linked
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
  if (response.result.content.length > maxEditableFileUnits)
    throw new Error('This file is too large to preview here.')
  if (linked && (!(await untracked()) || (await gitRoot(client, cwd)) !== root))
    throw new Error('The linked project file changed. Open it again.')
  return { root, content: response.result.content, origin: linked ? 'linked' : target.source }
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
  if (content.length > maxEditableFileUnits)
    throw new Error('This file is too large to save in the preview. Your edits have been kept.')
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
