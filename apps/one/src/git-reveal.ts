import type { WakuClient } from '@waku/client'

/** Resolve a Git status path against the checkout, not the task's working directory. */
export async function gitRevealPath(
  client: WakuClient,
  cwd: string,
  path: string,
): Promise<string> {
  if (
    !path ||
    path.includes('\0') ||
    path.split('/').some((part) => !part || part === '.' || part === '..')
  )
    throw new Error('The file path is unavailable.')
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
  return `${root.replace(/\/+$/, '')}/${path}`
}
