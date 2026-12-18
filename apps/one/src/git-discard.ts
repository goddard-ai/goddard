import type { GitFileChange, GitPanelSnapshot, WakuClient } from '@waku/client'

export type GitDiscardTarget = {
  path: string
  branch: string
  staged: GitFileChange | null
  unstaged: GitFileChange | null
  deletesFile: boolean
}

/** Describe all changes the daemon will discard, including both index and worktree. */
export function gitDiscardTarget(
  snapshot: GitPanelSnapshot,
  path: string,
): GitDiscardTarget | null {
  const staged = snapshot.staged.find((file) => file.path === path) ?? null
  const unstaged = snapshot.unstaged.find((file) => file.path === path) ?? null
  if (!staged && !unstaged) return null
  return {
    path,
    branch: snapshot.branch,
    staged,
    unstaged,
    deletesFile: Boolean(unstaged?.untracked || (staged && /^[ACR]/.test(staged.status))),
  }
}

/** Recheck the selected path before submitting the explicitly confirmed operation. */
export async function discardGitFile(
  client: WakuClient,
  cwd: string,
  base: string | null,
  target: GitDiscardTarget,
  isActive: () => boolean,
): Promise<void> {
  const inspected = await client.request({
    type: 'workspace',
    operation: { type: 'inspectGitPanel', cwd, base },
  })
  if (
    inspected.type !== 'workspace' ||
    inspected.result.type !== 'gitPanel' ||
    !inspected.result.snapshot
  )
    throw new Error('Could not recheck the checkout. Nothing was discarded.')
  const current = gitDiscardTarget(inspected.result.snapshot, target.path)
  if (!isActive() || JSON.stringify(current) !== JSON.stringify(target))
    throw new Error('The file or checkout changed. Review it before discarding.')
  try {
    const response = await client.request({
      type: 'workspace',
      operation: { type: 'discardFile', cwd, path: target.path },
    })
    if (response.type !== 'workspace' || response.result.type !== 'ack')
      throw new Error('The daemon did not confirm the discard.')
  } catch (cause) {
    throw new Error(
      `${cause instanceof Error ? cause.message : 'Discard failed.'} Check the file before trying again.`,
    )
  }
}
