import type { WakuClient } from '@waku/client'

/** Resolve a Git status path against the checkout, not the task's working directory. */
export async function gitRevealPath(
  client: WakuClient,
  cwd: string,
  path: string,
): Promise<string> {
  if (!validGitPath(path)) throw new Error('The file path is unavailable.')
  const root = await gitCheckoutRoot(client, cwd)
  return root === '/' ? '/' + path : root + '/' + path
}

export function validGitPath(path: string) {
  return (
    !!path &&
    !path.includes('\0') &&
    !path.split('/').some((part) => !part || part === '.' || part === '..')
  )
}

export async function gitCheckoutRoot(client: WakuClient, cwd: string) {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'inspectBranchMetadata', cwd, identity_only: true },
  })
  const root =
    response.type === 'workspace' && response.result.type === 'branchMetadata'
      ? response.result.snapshot?.repository
      : null
  if (!root || !root.startsWith('/') || root.includes('\0'))
    throw new Error('Could not find the Git checkout.')
  return root.replace(/\/+$/, '') || '/'
}

export function reviewMenuEntry(root: string | null, path: string | null) {
  if (!root || !path || !validGitPath(path)) return null
  return {
    absolutePath: root === '/' ? '/' + path : root + '/' + path,
    relativePath: path,
    name: path.split('/').at(-1)!,
    isDir: false,
  }
}
