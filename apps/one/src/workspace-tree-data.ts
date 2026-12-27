import type { WakuClient, WorkingTreeEntry } from '@waku/client'
import { fileFinderTarget, isWindowsWorkspacePath } from './file-finder-search'
import { validGitPath } from './git-reveal'
import { wireframePath } from './wireframe-requests'
import { gitRoot, type GitFileTarget } from './git-file-content'

// The tree and transcript speak workspace-relative paths. Match the finder
// and Git's repository-relative identity before choosing a tab or draft.
export async function workspaceEditorTarget(
  client: WakuClient,
  cwd: string,
  target: GitFileTarget,
): Promise<GitFileTarget> {
  if (target.source !== 'worktree' || target.root !== cwd || !validGitPath(target.path))
    return target
  const repository = await gitRoot(client, cwd).catch(() => null)
  // Wireframe feedback is routed by the task-relative path.
  if (!repository || (repository !== cwd && wireframePath(target.path))) return target
  const { root, ...file } = target
  return { ...file, ...fileFinderTarget(root, repository, target.path) }
}

export async function readWorkspaceTree(
  client: WakuClient,
  root: string,
  expanded: readonly string[],
): Promise<WorkingTreeEntry[]> {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'listTree', root, expanded_paths: [...expanded] },
  })
  if (response.type !== 'workspace' || response.result.type !== 'workingTree')
    throw new Error('Could not load the file tree.')
  return response.result.entries
}

/** Expand the current file's parents when they lie inside this workspace. */
export function fileTreeParents(
  cwd: string,
  repository: string | null,
  target: GitFileTarget,
): string[] {
  const windowsPath = isWindowsWorkspacePath(cwd)
  const trailing = windowsPath ? /[\\/]+$/ : /\/+$/
  let path = windowsPath ? target.path.replace(/\\/g, '/') : target.path
  const workspace = cwd.replace(trailing, '') || '/'
  const repo = repository?.replace(trailing, '') || (repository ? '/' : null)
  if (repo && repo !== workspace && !target.root) {
    const prefix =
      repo === '/' && workspace.startsWith('/')
        ? workspace.slice(1)
        : workspace.startsWith(`${repo}/`) || (windowsPath && workspace.startsWith(`${repo}\\`))
          ? windowsPath
            ? workspace.slice(repo.length + 1).replace(/\\/g, '/')
            : workspace.slice(repo.length + 1)
          : null
    if (!prefix || !path.startsWith(`${prefix}/`)) return []
    path = path.slice(prefix.length + 1)
  }
  const parts = path.split('/')
  parts.pop()
  if (parts.some((part) => !part || part === '.' || part === '..')) return []
  const separator = windowsPath && cwd.includes('\\') ? '\\' : '/'
  let current = workspace === '/' ? '' : workspace
  return parts.map((part) => {
    current += `${separator}${part}`
    return current
  })
}
