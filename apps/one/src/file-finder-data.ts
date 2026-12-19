import type { FileEntry, WakuClient } from '@waku/client'

/** List the files the selected workspace will use, on its owning daemon. */
export async function readFileFinderWorkspace(
  client: WakuClient,
  root: string,
  baseRef: string | null | undefined,
  active: () => boolean,
  linkedPaths: readonly string[] = [],
): Promise<{ entries: FileEntry[]; repository: string | null } | null> {
  const identity = await client.request({
    type: 'workspace',
    operation: { type: 'inspectBranchMetadata', cwd: root, identity_only: true },
  })
  if (!active()) return null
  if (identity.type !== 'workspace' || identity.result.type !== 'branchMetadata')
    throw new Error('Could not find the workspace.')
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
            ? { kind: 'baseRefWithUntracked', base_ref: baseRef, paths: [...linkedPaths] }
            : { kind: 'baseRef', base_ref: baseRef },
    },
  })
  if (!active()) return null
  if (response.type !== 'workspace' || response.result.type !== 'projectFiles')
    throw new Error('Could not list project files.')
  return {
    entries: response.result.entries,
    repository: identity.result.snapshot?.repository ?? null,
  }
}
