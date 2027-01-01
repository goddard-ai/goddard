import { readSelectedFileReview, reviewTarget } from './workspace-review-data'
import type { GitFileChange, GitPanelSnapshot, WakuClient } from '@waku/client'

type DiscardScope = {
  path: string
  branch: string
  head: string | null
  staged: GitFileChange | null
  unstaged: GitFileChange | null
  deletesFile: boolean
}

/** Describe all changes the daemon will discard, including both index and worktree. */
export function gitDiscardTarget(snapshot: GitPanelSnapshot, path: string): DiscardScope | null {
  const staged = snapshot.staged.find((file) => file.path === path) ?? null
  const unstaged = snapshot.unstaged.find((file) => file.path === path) ?? null
  if (!staged && !unstaged) return null
  return {
    path,
    branch: snapshot.branch,
    head: snapshot.head ?? null,
    staged,
    unstaged,
    deletesFile: Boolean(unstaged?.untracked || (staged && /^[ACR]/.test(staged.status))),
  }
}

async function readPatches(client: WakuClient, cwd: string, scope: DiscardScope) {
  return Promise.all(
    [scope.staged, scope.unstaged].map((file, index) =>
      file ? readSelectedFileReview(client, cwd, reviewTarget(file.path, index === 0)) : null,
    ),
  )
}

export type GitDiscardTarget = {
  scope: DiscardScope
  patches: Awaited<ReturnType<typeof readPatches>>
  client: WakuClient
  cwd: string
}

export async function prepareDiscard(
  client: WakuClient,
  cwd: string,
  snapshot: GitPanelSnapshot,
  path: string,
): Promise<GitDiscardTarget> {
  const scope = gitDiscardTarget(snapshot, path)
  if (!scope) throw new Error('The file changed. Review it before discarding.')
  const patches = await readPatches(client, cwd, scope)
  return { scope, patches, client, cwd }
}

/** Recheck the selected path before submitting the explicitly confirmed operation. */
export async function discardGitFile(
  client: WakuClient,
  cwd: string,
  base: string | null,
  target: GitDiscardTarget,
  isActive: () => boolean,
  verifyRoot?: () => Promise<boolean>,
): Promise<void> {
  const changed = 'The file or checkout changed. Review it before discarding.'
  if (!isActive() || client !== target.client || cwd !== target.cwd) throw new Error(changed)
  const expected = JSON.stringify(target.scope)
  async function checkScope() {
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
    const current = gitDiscardTarget(inspected.result.snapshot, target.scope.path)
    if (!current || !isActive() || JSON.stringify(current) !== expected) throw new Error(changed)
  }
  await checkScope()
  const patches = await readPatches(client, cwd, target.scope)
  if (
    !isActive() ||
    patches.some((data, index) => {
      const before = target.patches[index]
      return (
        data?.patch !== before?.patch ||
        data?.numstat !== before?.numstat ||
        data?.completeContext !== before?.completeContext
      )
    })
  )
    throw new Error(changed)
  // Git restores both layers. A staged-only diff cannot see an edit that
  // appeared in the working tree while the daemon was reading the index.
  await checkScope()
  if (!isActive() || (verifyRoot && (!(await verifyRoot()) || !isActive()))) throw new Error(changed)
  try {
    const response = await client.request({
      type: 'workspace',
      operation: { type: 'discardFile', cwd, path: target.scope.path },
    })
    if (response.type !== 'workspace' || response.result.type !== 'ack')
      throw new Error('The daemon did not confirm the discard.')
  } catch (cause) {
    throw new Error(
      `${cause instanceof Error ? cause.message : 'Discard failed.'} Check the file before trying again.`,
    )
  }
}
