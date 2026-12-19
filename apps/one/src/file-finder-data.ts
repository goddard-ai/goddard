import type { FileEntry, WakuClient } from '@waku/client'

/** List the files the selected workspace will use, on its owning daemon. */
export async function readFileFinderWorkspace(
  client: WakuClient,
  root: string,
  baseRef: string | null | undefined,
  active: () => boolean,
  linkedPaths: readonly string[] = [],
): Promise<{ entries: FileEntry[]; repository: string | null; plannedRef?: string } | null> {
  const needsDefault = baseRef !== undefined && !baseRef?.trim()
  const identity = await client.request({
    type: 'workspace',
    operation: { type: 'inspectBranchMetadata', cwd: root, identity_only: !needsDefault },
  })
  if (!active()) return null
  if (identity.type !== 'workspace' || identity.result.type !== 'branchMetadata')
    throw new Error('Could not find the workspace.')
  const metadata = identity.result.snapshot
  let plannedRef: string | undefined
  if (baseRef !== undefined) {
    if (!metadata?.repository) throw new Error('Could not find the planned worktree base.')
    if (
      needsDefault &&
      (!Array.isArray(metadata.branches) ||
        !('remote_default' in metadata) ||
        !('current' in metadata) ||
        !('detached_head' in metadata))
    )
      throw new Error('The daemon cannot resolve the planned worktree base.')
    const remote = metadata.remote_default
    plannedRef =
      baseRef?.trim() ||
      (remote
        ? metadata.branches?.some((branch) => branch.name === remote)
          ? remote
          : `origin/${remote}`
        : metadata.current || (metadata.detached_head ? 'HEAD' : undefined))
    if (!plannedRef || plannedRef.startsWith('-'))
      throw new Error('Could not find the planned worktree base.')
  }
  const response = await client.request({
    type: 'workspace',
    operation: {
      type: 'listProjectFiles',
      root,
      cap: 50_000,
      listing:
        baseRef === undefined
          ? { kind: 'workingTree' }
          : linkedPaths.length
            ? { kind: 'baseRefWithUntracked', base_ref: plannedRef!, paths: [...linkedPaths] }
            : { kind: 'baseRef', base_ref: plannedRef! },
    },
  })
  if (!active()) return null
  if (response.type !== 'workspace' || response.result.type !== 'projectFiles')
    throw new Error('Could not list project files.')
  return {
    entries: response.result.entries,
    repository: identity.result.snapshot?.repository ?? null,
    ...(plannedRef ? { plannedRef } : {}),
  }
}
